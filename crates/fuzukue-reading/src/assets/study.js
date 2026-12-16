(() => {
'use strict';
const $ = id => document.getElementById(id);
const template = document.documentElement.cloneNode(true);
const book = JSON.parse($('data').textContent);
const key = 'fuzukue.study.1.' + $('data').dataset.key;
const sourceOf = page => book.sections[page.origin];
const copy = value => structuredClone(value);
const clamp = (value,min,max) => Math.max(min,Math.min(max,value));
const fresh = (section,i) => ({
  origin:i, title:section.title, chapter:section.chapter, lecture:section.lecture,
  memo:'', credit:'', marks:[], objects:[]
});
let state = {
  pages:book.sections.map(fresh), index:0, left:0, tab:'lecture',
  sync:true, swap:false, terms:true, share:46, scroll:[0,0]
};
const current = () => state.pages[state.index];
const history = [], future = [];
let editing = false, selected = -1, pdf = null, pending, lastField;
const tell = message => $('status').textContent = message;
const node = (tag,text,cls) => {
  const el = document.createElement(tag);
  if (text !== undefined) el.textContent = text;
  if (cls) el.className = cls;
  return el;
};
function button(label,action,pressed) {
  const el = node('button',label);
  el.onclick = action;
  if (pressed !== undefined) el.setAttribute('aria-pressed',pressed);
  return el;
}
function restore(json) {
  if (!json) return;
  const s = JSON.parse(json);
  if (!Array.isArray(s.pages) || !s.pages[s.index] || !s.pages[s.left] ||
      !s.pages.every(p => (p.origin === -1 || Number.isInteger(p.origin) && sourceOf(p)) &&
        ['title','chapter','lecture','memo','credit'].every(k => typeof p[k] === 'string') &&
        Array.isArray(p.marks) && Array.isArray(p.objects) && p.objects.every(validObject)) ||
      !Array.isArray(s.scroll) || !Number.isFinite(s.share)) throw Error('保存形式');
  state = s;
}
try {
  restore($('state').textContent);
  restore(localStorage.getItem(key));
} catch { tell('復元できないデータあり。HTML で保存'); }
function save() {
  try {
    localStorage.setItem(key, JSON.stringify(state));
    tell('この端末に保存済み');
  } catch { tell('端末保存不可。保存 → HTML で退避'); }
}
function checkpoint(field) {
  if (!field || lastField !== field) {
    history.push(copy(state));
    if (history.length > 50) history.shift();
  }
  lastField = field;
  future.length = 0;
  controls();
}
function travel(from,to) {
  if (!from.length) return;
  to.push(state);
  state = from.pop();
  selected = -1;
  render(); save();
}
function input(label,object,name,multi,after) {
  const field = node(multi ? 'textarea' : 'input');
  field.className = 'field';
  field.value = object[name];
  field.placeholder = label;
  field.setAttribute('aria-label',label);
  field.oninput = () => {
    checkpoint(field);
    object[name] = field.value;
    after?.();
    save();
  };
  field.onblur = () => lastField = null;
  return field;
}
const terms = book.terms.flatMap(t => [t.term,...t.aliases].map(word => ({word,t})));
function help(t) {
  const b = button('',show);
  b.className = 'help';
  b.setAttribute('aria-label',t.term + ' の意味');
  b.setAttribute('aria-describedby','tip');
  const tip = $('tip');
  function show() {
    tip.textContent = t.term + '\n' + t.definition;
    tip.hidden = false;
    const r = b.getBoundingClientRect();
    tip.style.left = clamp(r.left-30,6,innerWidth-tip.offsetWidth-6)+'px';
    tip.style.top = (r.bottom+tip.offsetHeight+8 < innerHeight ? r.bottom+5 : Math.max(4,r.top-tip.offsetHeight-5))+'px';
  }
  b.onmouseenter = b.onfocus = show;
  b.onmouseleave = () => { if (document.activeElement !== b) tip.hidden = true; };
  b.onblur = () => tip.hidden = true;
  return b;
}
document.addEventListener('pointerdown',e => {
  if (!e.target.closest('.help,#tip')) $('tip').hidden = true;
});
document.addEventListener('keydown',e => {
  if (e.key === 'Escape') $('tip').hidden = true;
});

// Use UTF-16 offsets throughout. Help buttons have no text nodes, so browser
// Range.toString() and offsets in the original plain text stay identical.
function prose(text,field,page) {
  const box = node('div',undefined,'prose');
  box.dataset.field = field;
  box.page = page;
  const ends = new Map(), cuts = new Set([0,text.length]);
  if (state.terms) for (const {word,t} of terms) {
    for (let i = text.indexOf(word); i >= 0; i = text.indexOf(word,i+1)) {
      const end = i+word.length;
      if (!ends.has(end)) ends.set(end,new Set());
      ends.get(end).add(t);
      cuts.add(end);
    }
  }
  const marks = page.marks.filter(m => m.field === field && text.slice(m.a,m.b) === m.text);
  for (const m of marks) { cuts.add(m.a); cuts.add(m.b); }
  let start = 0;
  for (const end of [...cuts].sort((a,b) => a-b)) {
    const chunk = text.slice(start,end);
    box.append(marks.some(m => start>=m.a && end<=m.b) ? node('mark',chunk) : chunk);
    for (const t of ends.get(end) || []) box.append(help(t));
    start = end;
  }
  return box;
}
function selection() {
  const sel = getSelection();
  if (!sel.rangeCount || sel.isCollapsed) return;
  const r = sel.getRangeAt(0);
  const start = r.startContainer;
  const box = (start.nodeType === Node.ELEMENT_NODE ? start : start.parentElement)?.closest('[data-field]');
  if (!box || !box.contains(r.endContainer)) return;
  const before = document.createRange();
  before.selectNodeContents(box);
  before.setEnd(r.startContainer,r.startOffset);
  const a = before.toString().length, text = r.toString();
  return {page:box.page, mark:{field:box.dataset.field,a,b:a+text.length,text}};
}
$('highlight').onpointerdown = () => pending = selection();
$('highlight').onclick = () => {
  const range = pending || selection();
  pending = null;
  if (!range) return tell('同じ本文内で文字を選択');
  checkpoint();
  range.page.marks.push(range.mark);
  render(); save();
};
function locationLine(section) {
  if (!section) return '追加した節';
  const s = section.source;
  return [s.location,s.page && 'p. '+s.page,section.figure].filter(Boolean).join('  ·  ');
}
function renderSource() {
  const page = state.pages[state.left], section = sourceOf(page);
  const el = $('source');
  el.replaceChildren();
  if (!section) return el.append('追加した節。対応する原資料なし。');
  const s = section.source;
  el.append(node('div',section.chapter,'eyebrow'),node('h1',s.title),
    node('div',locationLine(section),'sub'),node('div','利用条件　'+s.rights,'rights'));
  if (s.url) {
    const a = node('a');
    a.href = s.url; a.target = '_blank'; a.rel = 'noopener noreferrer';
    if (['http:','https:'].includes(a.protocol)) {
      a.textContent = 'サイトを開く ↗  '+a.hostname;
      el.append(a);
    } else el.append('URL を開けない');
  }
  if (s.pdf) {
    const row = node('div',undefined,'row');
    row.append(button(pdf?.path === s.pdf ? '原文に戻る' : 'PDF を選択',() => {
      if (pdf?.path === s.pdf) {
        URL.revokeObjectURL(pdf.url); pdf = null; renderSource(); return;
      }
      const file = node('input'); file.type = 'file'; file.accept = '.pdf';
      file.onchange = async () => {
        const f = file.files[0];
        if (!f) return;
        if (f.name !== s.pdf.split('/').pop() || await f.slice(0,5).text() !== '%PDF-')
          return tell('指定された PDF を選択');
        if (pdf) URL.revokeObjectURL(pdf.url);
        pdf = {path:s.pdf,url:URL.createObjectURL(new Blob([f],{type:'application/pdf'}))};
        renderSource();
      };
      file.click();
    }),node('small',s.pdf));
    el.append(row);
    if (pdf?.path === s.pdf) {
      const frame = node('iframe');
      frame.title = s.title; frame.src = pdf.url+'#page='+(s.page||1);
      el.append(frame,node('small','PDF 非対応の環境では下の原文を参照'));
    }
  }
  if (s.quote) {
    const quote = node('blockquote');
    quote.append(prose(s.quote,'quote',page));
    el.append(quote);
  }
  if (s.original) el.append(prose(s.original,'original',page));
  else el.append(node('p','原文の収録なし。上の出典位置を参照。','sub'));
}
const tabs = {lecture:'講義',translation:'対訳',detail:'詳解',notes:'メモ',board:'図版'};
function renderLesson() {
  const page = current(), section = sourceOf(page);
  if (!Object.hasOwn(tabs,state.tab) || (state.tab === 'translation' && !section?.translation)) state.tab = 'lecture';
  const box = $('lesson');
  box.replaceChildren();
  $('tabs').replaceChildren();
  for (const [id,label] of Object.entries(tabs)) {
    if (id === 'translation' && !section?.translation) continue;
    $('tabs').append(button(label,() => {
      state.tab = id; state.scroll[1] = 0; renderLesson(); save();
    },state.tab === id));
  }
  if (editing) editPage(box,page);
  if (!editing || state.tab !== 'lecture') {
    box.append(node('div',page.chapter,'eyebrow'),node('h1',page.title));
  }
  box.append(node('div',locationLine(section),'sub'));
  switch (state.tab) {
    case 'lecture':
      if (editing) {
        const field = input('講義',page,'lecture',true,updateLists);
        field.rows = 12;
        box.append(field,input('配布用クレジット（任意）',page,'credit'));
      } else {
        box.append(prose(page.lecture,'lecture',page));
        if (page.objects.length) box.append(board(page.objects,false));
        if (page.credit) box.append(node('small',page.credit));
      }
      break;
    case 'translation':
      box.append(prose(section.translation,'translation',page)); break;
    case 'detail':
      box.append(node('h2','原稿の注記'),prose(section?.notes || '注記なし','notes',page));
      if (section) box.append(node('h2','編集前の講義 · '+section.title),prose(section.lecture,'initial',page));
      for (const link of book.related) {
        const a = node('a',link.title+' · '+link.path);
        if (document.documentElement.dataset.siblings === 'yes') {
          a.href = encodeURIComponent(link.path); a.download = link.path;
        }
        box.append(a,node('br'));
      }
      break;
    case 'notes':
      box.append(node('h2','個人メモ'),input('この節のメモ（非公開）',page,'memo',true),node('h2','マーカー'));
      page.marks.forEach((mark,i) => {
        const row = node('p',mark.text+' ');
        row.append(button('削除',() => {
          checkpoint(); page.marks.splice(i,1); render(); save();
        }));
        box.append(row);
      });
      break;
    case 'board':
      if (editing) editBoard(box,page);
      else if (page.objects.length) box.append(board(page.objects,false));
      else box.append(node('p','「写しを編集」でテキストや図を追加。'));
  }
  box.scrollTop = state.scroll[1];
}
function updateLists() {
  for (const [id,value] of [['list',state.index],['sourceList',state.left]]) {
    $(id).replaceChildren(...state.pages.map((p,i) => new Option((i+1)+'  '+p.chapter+' ・ '+p.title,i)));
    $(id).value = value;
  }
}
function controls() {
  $('undo').disabled = !history.length;
  $('redo').disabled = !future.length;
  $('prev').disabled = !state.index;
  $('next').disabled = state.index === state.pages.length-1;
  for (const id of ['sync','swap','terms']) $(id).setAttribute('aria-pressed',state[id]);
  $('edit').setAttribute('aria-pressed',editing);
  $('edit').textContent = editing ? '編集を終了' : '写しを編集';
}
function ratio(n) {
  state.share = clamp(n,25,75);
  $('panes').style.setProperty('--share',state.share+'%');
  $('split').setAttribute('aria-valuenow',Math.round(state.share));
}
function render() {
  lastField = pending = null;
  $('tip').hidden = true;
  controls(); updateLists(); ratio(state.share);
  $('panes').classList.toggle('reverse',state.swap);
  renderSource(); renderLesson();
  $('source').scrollTop = state.scroll[0];
}
function go(i,left=false) {
  if (state.sync || left) { state.left = i; state.scroll[0] = 0; }
  if (state.sync || !left) { state.index = i; selected = -1; state.scroll[1] = 0; }
  render(); save();
}
$('list').onchange = e => go(+e.target.value);
$('sourceList').onchange = e => go(+e.target.value,true);
$('prev').onclick = () => go(state.index-1);
$('next').onclick = () => go(state.index+1);
$('edit').onclick = () => {
  editing = !editing;
  if (editing && state.tab !== 'board') state.tab = 'lecture';
  state.scroll[1] = 0;
  render(); save();
};
for (const id of ['sync','swap','terms']) $(id).onclick = () => {
  state[id] = !state[id];
  if (id === 'sync' && state.sync) go(state.index);
  else { render(); save(); }
};
$('undo').onclick = () => travel(history,future);
$('redo').onclick = () => travel(future,history);
const vertical = matchMedia('(max-width:760px)');
function orientation() { $('split').setAttribute('aria-orientation',vertical.matches?'horizontal':'vertical'); }
vertical.onchange = orientation;
orientation();
$('split').onpointerdown = e => $('split').setPointerCapture(e.pointerId);
$('split').onpointermove = e => {
  if (!$('split').hasPointerCapture(e.pointerId)) return;
  const r = $('panes').getBoundingClientRect();
  const share = 100*(vertical.matches ? (e.clientY-r.top)/r.height : (e.clientX-r.left)/r.width);
  ratio(state.swap ? 100-share : share);
};
$('split').onlostpointercapture = save;
$('split').onkeydown = e => {
  if (!['ArrowUp','ArrowLeft','ArrowRight','ArrowDown'].includes(e.key)) return;
  e.preventDefault();
  ratio(state.share+((['ArrowUp','ArrowLeft'].includes(e.key) !== state.swap)?-3:3)); save();
};
let debounce;
['source','lesson'].forEach((id,i) => $(id).onscroll = () => {
  state.scroll[i] = $(id).scrollTop;
  $('tip').hidden = true;
  clearTimeout(debounce); debounce = setTimeout(save,250);
});

function editPage(box,page) {
  const row = node('div',undefined,'row');
  function change(action) {
    const pinned = state.pages[state.left];
    checkpoint();
    action();
    state.left = state.sync ? state.index : Math.max(0,state.pages.indexOf(pinned));
    selected = -1;
    state.scroll[1] = 0;
    render(); save();
  }
  function move(delta) {
    const target = state.index+delta;
    if (state.pages[target]) change(() => {
      state.pages.splice(state.index,1);
      state.pages.splice(target,0,page);
      state.index = target;
    });
  }
  row.append(button('↑ 前へ',() => move(-1)),button('↓ 後へ',() => move(1)),
    button('＋ 節',() => change(() => {
      state.pages.splice(++state.index,0,fresh({chapter:page.chapter,title:'新しい節',lecture:''},-1));
      state.tab = 'lecture';
    })),
    button('複製',() => change(() => {
      state.pages.splice(++state.index,0,{...copy(page),memo:'',marks:[]});
    })),
    button('節を削除',() => {
      if (state.pages.length === 1) return tell('最後の節は削除不可');
      if (confirm('写しからこの節と個人メモを削除？')) change(() => {
        state.pages.splice(state.index,1);
        state.index = Math.min(state.index,state.pages.length-1);
      });
    }));
  row.firstChild.disabled = !state.index;
  row.children[1].disabled = state.index === state.pages.length-1;
  box.append(row);
  if (state.tab === 'lecture') box.append(input('章',page,'chapter',false,updateLists),
    input('見出し',page,'title',false,updateLists));
}

function validObject(o) {
  return ['text','rect','arrow','image'].includes(o.type) &&
    ['x','y','w','h','size'].every(k => Number.isFinite(o[k])) &&
    ['left','center','right'].includes(o.align) && typeof o.text === 'string' &&
    /^#[0-9a-f]{6}$/i.test(o.color) &&
    (o.type !== 'image' || /^data:image\/png;base64,[A-Za-z0-9+/]+=*$/.test(o.src));
}
function position(el,o) {
  Object.assign(el.style,{left:o.x+'%',top:o.y+'%',width:o.w+'%',height:o.h+'%',
    color:o.color,fontSize:o.size/10+'cqw',textAlign:o.align,fontWeight:o.bold?'bold':'normal'});
}
function board(objects,editable) {
  const canvas = node('div',undefined,'board');
  objects.forEach((o,i) => {
    const el = node('div',undefined,'item');
    position(el,o);
    if (o.type === 'image') {
      const img = node('img');
      img.src = o.src; img.draggable = false; img.alt = '図版';
      el.append(img);
    } else if (o.type === 'text') {
      el.textContent = o.text;
    } else {
      const ns = 'http://www.w3.org/2000/svg';
      const svg = document.createElementNS(ns,'svg');
      svg.setAttribute('viewBox','0 0 100 100');
      svg.setAttribute('preserveAspectRatio','none');
      const path = document.createElementNS(ns,'path');
      path.setAttribute('d',o.type === 'rect' ? 'M0 0H100V100H0Z' : 'M0 25H50V0L100 50 50 100V75H0Z');
      path.setAttribute('fill',o.color);
      svg.append(path); el.append(svg);
    }
    if (editable) {
      el.classList.add('movable');
      if (selected === i) el.classList.add('selected');
      el.append(node('span','','handle'));
      el.onpointerdown = e => {
        e.preventDefault();
        selected = i;
        const resize = e.target.classList.contains('handle');
        const r = canvas.getBoundingClientRect(), start = {...o};
        el.setPointerCapture(e.pointerId);
        let moved = false;
        el.onpointermove = v => {
          if (!el.hasPointerCapture(v.pointerId)) return;
          if (!moved) checkpoint();
          moved = true;
          const dx = 100*(v.clientX-e.clientX)/r.width, dy = 100*(v.clientY-e.clientY)/r.height;
          if (resize) {
            o.w = clamp(start.w+dx,3,100-o.x);
            o.h = clamp(start.h+dy,3,100-o.y);
          } else {
            o.x = clamp(start.x+dx,0,100-o.w);
            o.y = clamp(start.y+dy,0,100-o.h);
          }
          position(el,o);
        };
        el.onlostpointercapture = () => { renderLesson(); save(); };
      };
    }
    canvas.append(el);
  });
  return canvas;
}
function editBoard(box,page) {
  const objects = page.objects;
  const row = node('div',undefined,'row');
  function add(type,src) {
    checkpoint();
    const n = objects.length%6*6+6;
    objects.push({type,src,x:n,y:n,w:type==='text'?55:32,h:type==='image'?40:20,
      size:32,align:'left',bold:false,color:type==='text'?'#193944':'#259487',text:type==='text'?'テキスト':''});
    selected = objects.length-1;
    renderLesson(); save();
  }
  const image = node('input'); image.type = 'file'; image.accept = 'image/jpeg,image/png';
  image.onchange = async () => {
    const f = image.files[0];
    if (!f) return;
    try {
      if (!['image/png','image/jpeg'].includes(f.type) || f.size>12000000) throw Error();
      const bitmap = await createImageBitmap(f);
      const c = node('canvas'), scale = Math.min(1,1600/Math.max(bitmap.width,bitmap.height));
      c.width = Math.max(1,Math.round(bitmap.width*scale));
      c.height = Math.max(1,Math.round(bitmap.height*scale));
      c.getContext('2d').drawImage(bitmap,0,0,c.width,c.height);
      bitmap.close();
      if (page === current()) add('image',c.toDataURL());
    } catch { tell('画像を読めない。12 MB 以下の PNG / JPEG を使用'); }
  };
  row.append(button('＋ 文字',() => add('text')),button('四角',() => add('rect')),
    button('矢印',() => add('arrow')),button('画像',() => image.click()));
  let drawing = board(objects,true);
  box.append(row,drawing,node('small','ドラッグで移動・右下で伸縮。重なりや文字のはみ出しは出力前に確認。'));
  const o = objects[selected];
  if (!objects.length) return;
  const picker = node('select');
  picker.setAttribute('aria-label','図形の選択');
  objects.forEach((item,i) => picker.add(new Option((i+1)+' · '+item.type,i)));
  picker.selectedIndex = o ? selected : -1;
  picker.onchange = () => { selected = picker.selectedIndex; renderLesson(); };
  row.append(picker);
  if (!o) return;
  function redraw() {
    const next = board(objects,true);
    drawing.replaceWith(next); drawing = next;
  }
  function adjust(fn) { checkpoint(); fn(); renderLesson(); save(); }
  const style = node('div',undefined,'row');
  if (o.type !== 'image') {
    const color = node('input'); color.type = 'color'; color.value = o.color;
    color.setAttribute('aria-label','色');
    color.onchange = () => adjust(() => o.color = color.value);
    style.append(color);
  }
  if (o.type === 'text') {
    style.append(button('−',() => adjust(() => o.size = Math.max(12,o.size-2))),
      node('small',o.size),button('＋',() => adjust(() => o.size = Math.min(120,o.size+2))),
      button('太字',() => adjust(() => o.bold = !o.bold),o.bold));
    for (const [dir,label] of [['left','左'],['center','中央'],['right','右']])
      style.append(button(label,() => adjust(() => o.align = dir),o.align === dir));
    box.append(input('テキスト',o,'text',true,redraw));
  }
  style.append(button('水平中央',() => adjust(() => o.x = (100-o.w)/2)),
    button('図形を削除',() => adjust(() => { objects.splice(selected,1); selected = -1; })));
  box.append(style);
}

// All full-fidelity saves are private. Rebuild from the pristine shell so
// transient DOM (including PDF blob URLs) never enters a saved copy.
function download(name,body,type) {
  const link = node('a');
  link.href = URL.createObjectURL(new Blob([body],{type}));
  link.download = name; link.click();
  setTimeout(() => URL.revokeObjectURL(link.href),30000);
}
$('save').onclick = () => $('files').showModal();
for (const b of document.querySelectorAll('.close')) b.onclick = () => b.closest('dialog').close();
$('snapshot').onclick = () => {
  const html = template.cloneNode(true);
  html.querySelector('#state').textContent = JSON.stringify(state).replaceAll('<','\\u003c');
  html.querySelector('#data').dataset.key = crypto.randomUUID();
  download('private.study.html','<!doctype html>\n'+html.outerHTML,'text/html');
};
$('markdown').onclick = () => {
  const used = new Set(), reserved = new Set(book.sections.map(s => s.id));
  const sections = [];
  for (const p of state.pages) {
    const {title,chapter,lecture} = p;
    if (![title,chapter,lecture].every(t => t.trim() && !/<(?:\/?[a-z][a-z0-9:-]*(?:\s[^>]*)?\/?|![^>]*)>/i.test(t)))
      return alert('章・見出し・講義に空欄や HTML タグがあるため保存不可。');
    const base = copy(sourceOf(p) || {source:{title:'自作',location:'追加節',rights:'個人用・再配布未確認'}});
    let id = base.id, seq = sections.length+1;
    if (!id || used.has(id)) {
      do { id = 'copy-'+seq++; } while (reserved.has(id) || used.has(id));
    }
    used.add(id);
    sections.push({...base,id,title,chapter,lecture});
  }
  const fence = String.fromCharCode(96).repeat(3);
  download('private.study.md',fence+'fuzukue-study\n'+JSON.stringify({...book,sections},null,2)+'\n'+fence+'\n','text/markdown');
};

// Distribution receives a positive list of fields from explicitly checked
// pages. No access to the source, glossary, annotations or viewer state.
$('share').onclick = () => {
  $('checks').replaceChildren(...state.pages.map((p,i) => {
    const label = node('label'), check = node('input');
    check.type = 'checkbox';
    label.append(check,' '+(i+1)+' · '+p.title+' （配布可）',node('br'),
      node('small',sourceOf(p)?.source.rights || '自作・権利要確認'));
    return label;
  }));
  $('publish').showModal();
};
function publish(format) {
  const pages = [];
  $('checks').querySelectorAll('input').forEach((check,i) => {
    if (!check.checked) return;
    const {title,chapter,lecture,credit,objects} = state.pages[i];
    pages.push({title,chapter,lecture,credit,objects});
  });
  if (!pages.length) return alert('配布できる節を選択');
  $('publish').close();
  if (format === 'pptx') {
    try {
      download('lecture.pptx',studySlides(pages),'application/vnd.openxmlformats-officedocument.presentationml.presentation');
    } catch {
      alert('PPTX を作れない。節数または図版の容量を減らして再試行。');
    }
    return;
  }
  const sheets = pages.map(p => {
    const sheet = node('div',undefined,'sheet');
    sheet.append(node('div',p.chapter,'eyebrow'),node('h1',p.title),node('div',p.lecture,'prose'));
    if (p.objects.length) sheet.append(board(p.objects,false));
    if (p.credit) sheet.append(node('small',p.credit));
    return sheet;
  });
  if (format === 'handout') {
    const css = document.querySelector('style').textContent;
    const head = '<!doctype html><html lang="ja"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src \'none\';style-src \'unsafe-inline\';img-src data:"><title>講義</title><style>';
    download('lecture.html',head+css+'#paper{display:block;max-width:48rem;margin:auto;background:white;overflow-wrap:anywhere}@media screen{#paper{padding:5%}.sheet{margin-bottom:4em}}</style><main id="paper">'+sheets.map(s => s.outerHTML).join('')+'</main></html>','text/html');
    return;
  }
  $('paper').replaceChildren(...sheets);
  window.print();
}
window.onafterprint = () => $('paper').replaceChildren('「配布・印刷」から配布できる節を選択。');
for (const id of ['handout','print','pptx']) $(id).onclick = () => publish(id);
$('name').textContent = book.title;
render();
})();
