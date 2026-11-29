use super::*;

#[test]
fn sidebar_controls_fit_and_menus_stay_open_for_mouse_and_touch() {
    let (result, completed) = std::sync::mpsc::channel();
    crate::test_app::headless().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        math::init(cx);
        let (handle, view) = open_workbench(cx).unwrap();
        cx.spawn(async move |cx| {
            let runner = Runner { handle, view, target: None, output: PathBuf::new(), read_only: false, seen: HashMap::new() };
            let outcome = (|| -> Result<()> {
                let temp = tempfile::tempdir()?;
                let (out, messages) = std::sync::mpsc::channel();
                runner.update(cx, |view, window, cx| {
                    view.out = out.into();
                    window.resize(size(px(1480.), px(900.)));
                    view.appearance.isolate_shot_settings(temp.path().join("settings.toml"));
                    seed_workspace_sidebar(view, window, cx);
                })?;
                runner.frame(cx)?;
                let bounds = |cx: &mut AsyncApp, id: &str| {
                    runner.update(cx, |_, window, _| window.shot_element_bounds(id))?
                        .with_context(|| format!("missing sidebar element {id}"))
                };
                let click = |cx: &mut AsyncApp, id: &str| runner.click(cx, ClickTarget::Element { id: id.into() });
                let wide = "thread-row-title-selected";
                let menu = "thread-menu-selected";
                assert!(bounds(cx, menu)?.top() >= bounds(cx, wide)?.bottom());
                let divider = bounds(cx, "sidebar-divider")?.center();
                runner.drag(cx, divider, divider + point(px(100.), px(0.)))?;
                runner.frame(cx)?;
                assert!(bounds(cx, menu)?.center().y < bounds(cx, wide)?.bottom());

                runner.hover_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                click(cx, "thread-menu-idle")?;
                runner.frame(cx)?;
                runner.hover_element(cx, "thread-rename")?;
                runner.frame(cx)?;
                bounds(cx, "thread-menu-idle")?;
                click(cx, "thread-rename")?;
                runner.frame(cx)?;
                bounds(cx, "cancel-thread-title")?;
                click(cx, "cancel-thread-title")?;
                runner.frame(cx)?;

                runner.tap_element(cx, "thread-row-title-idle")?;
                runner.frame(cx)?;
                assert!(bounds(cx, "thread-menu-idle")?.center().y < bounds(cx, "thread-row-title-idle")?.bottom());
                runner.tap_element(cx, "thread-menu-idle")?;
                runner.frame(cx)?;
                runner.tap_element(cx, "thread-rename")?;
                runner.frame(cx)?;
                bounds(cx, "cancel-thread-title")?;
                click(cx, "cancel-thread-title")?;
                runner.update(cx, |view, _, cx| seed_sidebar_plan(view, cx))?;
                runner.frame(cx)?;
                bounds(cx, "thread-busy-idle")?;
                let visible = |id: &str, cx: &mut AsyncApp| runner.update(cx, |_, window, _| window.shot_element_bounds(id).is_some());
                assert!(!visible("thread-close-button-idle", cx)?);
                click(cx, "thread-menu-idle")?;
                runner.frame(cx)?;
                click(cx, "thread-archive")?;
                assert!(!messages.try_iter().any(|message| match message {
                    fuzukue_proto::ClientMsg::InWorkspace { request, .. } => matches!(*request, fuzukue_proto::ClientMsg::ArchiveThread { .. }),
                    fuzukue_proto::ClientMsg::ArchiveThread { .. } => true,
                    _ => false,
                }));
                click(cx, "thread-tool-plan")?;
                runner.frame(cx)?;
                click(cx, "thread-goal-pause")?;
                assert!(messages.try_iter().any(|message| {
                    let request = match message {
                        fuzukue_proto::ClientMsg::InWorkspace { request, .. } => *request,
                        request => request,
                    };
                    matches!(request, fuzukue_proto::ClientMsg::PauseGoal { session } if session == "idle")
                }));
                runner.update(cx, |view, _, cx| {
                    let mut plan = view.thread_info.plans["idle"].0.clone();
                    plan.paused_by_user = true;
                    view.on_event(ServerEvent::PlanChanged {
                        session: "idle".into(), plan, progress: None, parallel_limits: Default::default(),
                    }, cx);
                })?;
                runner.frame(cx)?;
                bounds(cx, "thread-close-button-idle")?;
                Ok(())
            })();
            result.send(outcome).unwrap();
            cx.update(|cx| cx.quit());
        }).detach();
    });
    completed.recv().unwrap().unwrap();
}
