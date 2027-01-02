//! A read-only, independently composed presentation. Both windows observe
//! the same session. The projection never renders the controls or editor.
use super::*;
use gpui_kit::base::ElementExt as _;
mod controls;
mod deck;
use deck::{stamp_time, Deck, Image, Move};
use gpui_kit::{img, AnyWindowHandle, App, FocusHandle, ObjectFit, RenderImage};
use std::{collections::HashSet, sync::Arc};

impl Desk {
    pub(super) fn open_presentation(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || self.remote && self.dirty(cx)
        {
            self.status = tr!("v3-show-busy").into();
            return;
        }
        self.present_source(None, w, cx)
    }
    pub(super) fn present_source(&mut self, linked: Option<String>, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || self.remote && linked.is_some()
        {
            return;
        }
        let alternate = linked.is_some();
        let request = engine::Draw {
            width_px: Some(Image::Full(self.page).width()),
            tone: paper::Tone::Original,
            file: self.file.clone(),
            source: linked.unwrap_or_else(|| text(&self.source, cx)),
            page: if alternate { 0 } else { self.page },
            remote: self.remote,
            revision: self.known.source.clone(),
            inputs: if self.remote {
                Files::new()
            } else {
                self.inputs.clone()
            },
        };
        let mut renderer = Renderer::new(self.config.endpoint.connection());
        let mut private = if alternate {
            HashMap::new()
        } else {
            self.presenter_text(cx)
        };
        if let Some((source, slides)) = self.paper.read(cx).notes_data(cx) {
            for slide in slides {
                if let Some(range) = slide.notes {
                    let note = source[range].trim();
                    if !note.is_empty() {
                        for page in slide.first..=slide.last {
                            private.entry(page).or_default().push(note.to_string());
                        }
                    }
                }
            }
        }
        let session = cx.new(|cx| {
            cx.on_release(|s: &mut Session, cx| {
                for (_, img) in s.frames.drain() {
                    cx.drop_image(img, None)
                }
            })
            .detach();
            Session {
                private,
                name: fuzukue_v3::leaf(&request.file).to_owned(),
                ..Default::default()
            }
        });
        if Screen::open(session.clone(), false, w.window_handle(), cx).is_err() {
            self.status = tr!("v3-show-error").into();
            return;
        }
        session.update(cx, |_, cx| {
            cx.spawn(async move |session, cx| {
                let (renderer, result) = smol::unblock(move || {
                    let result = renderer.draw(&request);
                    (renderer, result)
                })
                .await;
                let _ = session.update(cx, |s, cx| {
                    if let Ok(page) = result {
                        s.deck = Deck::new(page.slide_ranges(), page.index);
                        s.index = renderer.index.clone();
                        let key = Image::Full(page.index);
                        s.links.insert(key, page.slide_links());
                        let (rev, img) = page.into_projection();
                        s.revision = rev;
                        s.frames.insert(key, img);
                        s.renderer = Some(renderer);
                    }
                    s.error = s.deck.is_none();
                    s.pump(cx);
                });
            })
            .detach();
        });
    }
}

#[derive(Default)]
struct Session {
    private: HashMap<usize, Vec<String>>,
    index: Arc<crate::waypoints::Index>,
    name: String,
    deck: Option<Deck>,
    revision: u64,
    renderer: Option<Renderer>,
    frames: HashMap<Image, Arc<RenderImage>>,
    links: HashMap<Image, Vec<([f32; 4], usize)>>,
    returns: Vec<usize>,
    failed: HashSet<Image>,
    error: bool,
    audience: Option<AnyWindowHandle>,
    blank: bool,
}

impl Session {
    // One request at a time on our own connection. Re-evaluate priorities
    // after completion so rapid navigation never queues a whole book.
    fn pump(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(deck) = self.deck.as_mut() else {
            return;
        };
        if self.frames.contains_key(&Image::Full(deck.target)) {
            deck.present(deck.target, Instant::now());
        }
        let wanted = deck.wanted();
        self.frames.retain(|key, img| {
            if wanted.contains(key) {
                return true;
            }
            let img = img.clone();
            cx.defer(move |cx| cx.drop_image(img, None));
            false
        });
        self.links.retain(|key, _| wanted.contains(key));
        self.failed.retain(|k| wanted.contains(k));
        let Some(key) = wanted
            .into_iter()
            .find(|key| !self.frames.contains_key(key) && !self.failed.contains(key))
        else {
            return;
        };
        let Some(mut renderer) = self.renderer.take() else {
            return;
        };
        let rev = self.revision;
        cx.spawn(async move |session, cx| {
            let (renderer, result) = smol::unblock(move || {
                let result = renderer.adjacent(rev, key.page(), key.width());
                (renderer, result)
            })
            .await;
            let _ = session.update(cx, |s, cx| {
                s.renderer = Some(renderer);
                match result {
                    Ok(page) => {
                        if matches!(key, Image::Full(_)) {
                            s.links.insert(key, page.slide_links());
                        }
                        s.frames.insert(key, page.into_projection().1);
                    }
                    Err(_) => {
                        s.failed.insert(key);
                    }
                }
                s.pump(cx);
            });
        })
        .detach();
    }

    fn apply(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(deck) = &mut self.deck else { return };
        match action {
            Action::Digit(digit) => {
                if deck.jump.len() < 9 {
                    deck.jump.push(digit);
                }
            }
            Action::Erase => {
                deck.jump.pop();
            }
            Action::CancelJump => deck.jump.clear(),
            Action::Jump => deck.confirm_jump(),
            Action::Follow(page) if page < deck.count() => {
                if self.returns.len() >= 64 {
                    self.returns.remove(0);
                }
                self.returns.push(deck.page);
                deck.navigate(Move::Select(deck.index(page)));
                deck.target = page;
            }
            Action::Return => {
                if let Some(page) = self.returns.pop() {
                    deck.target = page;
                    deck.grid = None;
                    deck.jump.clear()
                }
            }
            Action::Move(m) => deck.navigate(m),
            Action::Grid => deck.toggle_grid(),
            Action::Browse(next) => deck.browse(next),
            Action::Black if self.audience.is_some() => self.blank = !self.blank,
            Action::Time => {
                deck.clock.toggle(deck.index(deck.page), Instant::now());
            }
            Action::Reset => deck.clock = Default::default(),
            Action::Retry => self.failed.clear(),
            _ => return,
        }
        self.pump(cx);
    }

    fn picture(&self, key: Image) -> Div {
        div()
            .relative()
            .size_full()
            .when_some(self.frames.get(&key), |p, img_data| {
                p.child(
                    img(img_data.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
            })
    }

    fn projection(&self) -> Div {
        let black = div().size_full().bg(gpui_kit::rgb(0));
        if self.blank {
            return black;
        }
        match &self.deck {
            None => black,
            Some(deck) => black.child(self.picture(Image::Full(deck.page))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Search,
    Follow(usize),
    Return,
    Digit(char),
    Erase,
    CancelJump,
    Jump,
    Move(Move),
    Grid,
    Browse(bool),
    Project,
    Fullscreen,
    Black,
    Time,
    Reset,
    Retry,
    Escape,
}

fn key_action(key: &str, grid: bool, audience: bool, entering: bool) -> Option<Action> {
    use deck::Move as M;
    use Action::*;
    if !audience {
        if let [digit @ b'0'..=b'9'] = key.as_bytes() {
            return Some(Digit(char::from(*digit)));
        }
        if entering && !matches!(key, "b" | "f" | "t") {
            return match key {
                "escape" => Some(CancelJump),
                "backspace" => Some(Erase),
                "enter" => Some(Jump),
                _ => None,
            };
        }
    }
    Some(match key {
        "escape" => Escape,
        "f" => Fullscreen,
        "b" => Black,
        "g" if !audience => Grid,
        "t" if !audience => Time,
        "left" | "pageup" if grid && !audience => Browse(false),
        "right" | "pagedown" if grid && !audience => Browse(true),
        "right" | "space" | "enter" | "pagedown" => Move(M::Forward),
        "left" | "backspace" | "pageup" => Move(M::Backward),
        "up" => Move(M::PreviousSlide),
        "down" => Move(M::NextSlide),
        "home" => Move(M::First),
        "end" => Move(M::Last),
        _ => return None,
    })
}

struct Screen {
    query: Option<Entity<gpui_kit::component::input::InputState>>,
    session: Entity<Session>,
    audience: bool,
    focus: FocusHandle,
}

impl Screen {
    fn open(
        session: Entity<Session>,
        audience: bool,
        parent: AnyWindowHandle,
        cx: &mut App,
    ) -> Result<AnyWindowHandle> {
        let (width, height) = if audience {
            (960., 540.)
        } else {
            (1120., 730.)
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(width), px(height)), cx)),
            window_min_size: (!audience).then(|| size(px(780.), px(500.))),
            ..Default::default()
        };
        let window = cx.open_window(options, move |w, cx| {
            w.set_window_title(if audience {
                tr!("v3-show-screen")
            } else {
                tr!("v3-show-title")
            });
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|cx| {
                cx.observe(&session, |_, _, cx| cx.notify()).detach();
                let child = w.window_handle();
                // Closing the workspace (including for updates) closes both
                // dependent windows. Closing projection preserves rehearsal.
                let closed = cx.on_window_closed(move |cx, id| {
                    if id == parent.window_id() {
                        cx.defer(move |cx| {
                            let _ = child.update(cx, |_, w, _| w.remove_window());
                        });
                    }
                });
                cx.on_release(move |this: &mut Self, cx| {
                    drop(closed);
                    if audience {
                        this.session.update(cx, |s, cx| {
                            if s.audience == Some(child) {
                                s.audience = None;
                                s.blank = false;
                                cx.notify();
                            }
                        })
                    }
                })
                .detach();
                if !audience {
                    cx.spawn(async move |screen, cx| loop {
                        smol::Timer::after(Duration::from_millis(500)).await;
                        if screen
                            .update(cx, |s, cx| {
                                if s.session
                                    .read(cx)
                                    .deck
                                    .as_ref()
                                    .is_some_and(|d| d.clock.running())
                                {
                                    cx.notify()
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    })
                    .detach();
                }
                Self {
                    query: None,
                    session,
                    audience,
                    focus,
                }
            })
        })?;
        Ok(window.into())
    }

    fn perform(&mut self, mut action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if !self.audience
            && (action == Action::Search || (action == Action::Escape && self.query.is_some()))
        {
            if self.query.take().is_some() {
                w.focus(&self.focus, cx);
            } else {
                let q = cx.new(|cx| {
                    gpui_kit::component::input::InputState::new(w, cx).placeholder(tr!("nav-query"))
                });
                cx.subscribe_in(&q, w, |_, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify()
                    }
                })
                .detach();
                q.update(cx, |q, cx| q.focus(w, cx));
                self.query = Some(q);
            }
            cx.notify();
            return;
        }
        if matches!(action, Action::Follow(_)) && self.query.take().is_some() {
            w.focus(&self.focus, cx);
        }
        let session = self.session.read(cx);
        let projection = session.audience;
        if action == Action::Escape {
            if self.audience {
                w.remove_window();
                return;
            }
            if session.deck.as_ref().is_some_and(|d| d.grid.is_some()) {
                action = Action::Grid;
            } else if projection.is_some() {
                action = Action::Project;
            } else {
                w.remove_window();
                return;
            }
        }
        if action == Action::Fullscreen && self.audience {
            w.toggle_fullscreen();
            return;
        }
        if matches!(action, Action::Project | Action::Fullscreen) {
            if session.deck.is_none() {
                return;
            }
            if let Some(other) = projection {
                let _ = other.update(cx, |_, w, _| {
                    if action == Action::Project {
                        w.remove_window()
                    } else {
                        w.toggle_fullscreen()
                    }
                });
                return;
            }
            match Self::open(self.session.clone(), true, w.window_handle(), cx) {
                Ok(handle) => {
                    self.session.update(cx, |s, cx| {
                        s.audience = Some(handle);
                        s.error = false;
                        cx.notify()
                    });
                    if action == Action::Fullscreen {
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, w, _| w.toggle_fullscreen());
                        });
                    }
                }
                Err(_) => self.session.update(cx, |s, cx| {
                    s.error = true;
                    cx.notify()
                }),
            }
            return;
        }
        self.session.update(cx, |s, cx| s.apply(action, cx));
    }
}

fn slide_point((w, h): (f32, f32), aspect: f32, (x, y): (f32, f32)) -> Option<(f32, f32)> {
    if w <= 0. || h <= 0. || aspect <= 0. {
        return None;
    }
    let width = w.min(h * aspect);
    let height = width / aspect;
    let x = (x - (w - width) / 2.) / width;
    let y = (y - (h - height) / 2.) / height;
    ((0.0..1.).contains(&x) && (0.0..1.).contains(&y)).then_some((x, y))
}
impl Screen {
    fn linked(&self, display: Div, session: &Session, cx: &Context<Self>) -> impl IntoElement {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let area = bounds.clone();
        let shown = session.deck.as_ref().map(|d| d.page);
        display
            .id("linked-slide")
            .on_prepaint(move |b, _, _| area.set(Some(b)))
            .on_click(cx.listener(move |s, e: &gpui_kit::ClickEvent, w, cx| {
                let session = s.session.read(cx);
                let Some(deck) = session.deck.as_ref() else {
                    return;
                };
                if shown != Some(deck.page) || s.audience && session.blank {
                    return;
                }
                let key = Image::Full(deck.page);
                let Some(image) = session.frames.get(&key) else {
                    return;
                };
                let size = image.size(0);
                let Some(b) = bounds.get() else { return };
                let p = e.position();
                let point = slide_point(
                    (b.size.width.into(), b.size.height.into()),
                    size.width.0 as f32 / size.height.0 as f32,
                    ((p.x - b.left()).into(), (p.y - b.top()).into()),
                );
                let to = point.and_then(|(x, y)| {
                    session
                        .links
                        .get(&key)?
                        .iter()
                        .find(|([a, b, c, d], _)| *a <= x && x < *c && *b <= y && y < *d)
                        .map(|(_, to)| *to)
                });
                if let Some(page) = to {
                    s.perform(Action::Follow(page), w, cx)
                } else if s.audience {
                    s.perform(Action::Move(Move::Forward), w, cx)
                }
            }))
    }
}
impl Render for Screen {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session.read(cx);
        let content = if self.audience {
            self.linked(session.projection(), session, cx)
                .into_any_element()
        } else {
            self.controls(session, w, cx).into_any_element()
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if w.has_marked_text(cx) || (s.query.is_some() && e.keystroke.key != "escape") {
                    return;
                }
                let key = &e.keystroke;
                let m = key.modifiers;
                if m.control || m.alt || m.platform || m.shift {
                    return;
                }
                let deck = s.session.read(cx).deck.as_ref();
                let grid = deck.is_some_and(|d| d.grid.is_some());
                let entering = deck.is_some_and(|d| !d.jump.is_empty());
                if let Some(action) = key_action(&key.key, grid, s.audience, entering) {
                    if !e.is_held || matches!(action, Action::Move(_) | Action::Browse(_)) {
                        s.perform(action, w, cx)
                    }
                    cx.stop_propagation();
                }
            }))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_overview_never_becomes_the_projector_controls() {
        assert_eq!(
            key_action("2", false, false, false),
            Some(Action::Digit('2'))
        );
        assert_eq!(key_action("2", false, true, false), None);
        assert_eq!(key_action("enter", false, false, true), Some(Action::Jump));
        assert_eq!(
            key_action("escape", false, false, true),
            Some(Action::CancelJump)
        );
        assert_eq!(key_action("b", false, true, true), Some(Action::Black));
        assert_eq!(key_action("b", false, false, true), Some(Action::Black));
        assert_eq!(
            key_action("right", true, false, false),
            Some(Action::Browse(true))
        );
        assert_eq!(
            key_action("right", true, true, false),
            Some(Action::Move(Move::Forward))
        );
        assert_eq!(key_action("g", false, true, false), None);
        assert_eq!(key_action("t", false, true, false), None);
        assert_eq!(key_action("b", false, true, false), Some(Action::Black));
    }
}

#[test]
fn navigation_does_not_hit_letterboxing() {
    assert_eq!(
        slide_point((800., 800.), 2., (400., 400.)),
        Some((0.5, 0.5))
    );
    assert_eq!(slide_point((800., 800.), 2., (400., 100.)), None);
    assert_eq!(slide_point((800., 400.), 1., (100., 200.)), None);
    assert_eq!(
        slide_point((800., 400.), 1., (300., 200.)),
        Some((0.25, 0.5))
    );
}
