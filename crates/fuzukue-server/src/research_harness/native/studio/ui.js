'use strict';
// The capability stays in this tab's memory. No cookies or local storage.
const token = location.hash.slice(1);
history.replaceState(null, '', '/');
const $ = id => document.getElementById(id);
const page = $('page'), source = $('source'), picker = $('item');
let project, card, header, saved, ending, reviewed, timer, point, slide, pending = false;
let editingNote, imageIndex, quoteKind = '';
let directClicks = true;
const writing = () => project?.family === 'writing';
const dirty = () => writing() && !!card && source.value !== saved;
const hasNote = () => !!(editingNote || $('text').value || $('quote').value || point);

function state(message, error = false) {
  $('state').dataset.error = String(error);
  $('state').textContent = message;
}
function options(select, values) {
  select.replaceChildren(...values.map(value => new Option(value || 'スライド全体', value)));
}
function controls() {
  for (const id of ['item','reload','preview','add','target','text','quote','selection']) $(id).disabled = pending;
  for (const id of ['single','cancelEdit']) $(id).disabled = pending;
  for (const id of ['quote','target','removePoint','selection','media']) $(id).disabled = pending || !!editingNote;
  for (const button of $('history').querySelectorAll('button')) button.disabled = pending || hasNote();
  $('previous').disabled = pending || picker.selectedIndex <= 0;
  $('next').disabled = pending || picker.selectedIndex === picker.length - 1;
  $('save').disabled = pending || !dirty() || source.value !== reviewed;
  $('add').disabled = pending || dirty() || !$('text').value.trim() || $('text').value.trim() === editingNote?.text;
  $('showNotes').disabled = pending || dirty();
}
async function api(payload) {
  const response = await fetch('/api', {
    method:'POST', cache:'no-store', credentials:'omit', redirect:'error',
    headers:{'Content-Type':'application/json','X-Fuzukue-Session':token},
    body:JSON.stringify(payload)
  });
  if (response.status === 403) throw Error('ターミナルに表示された URL を新しいタブで開いてください。');
  if (response.status === 413) throw Error('送信サイズの上限は 2 MiB です。');
  const value = await response.json();
  if (!response.ok) throw Error(value.error || '処理できませんでした。');
  return value;
}
async function task(work, editing = false) {
  if (pending) return;
  clearTimeout(timer);
  pending = true;
  source.readOnly = !editing;
  controls();
  try { await work(); }
  catch (error) { state(error.message, true); }
  finally { pending = false; source.readOnly = false; controls(); }
}
function revision(hash) { $('revision').textContent = '版 ' + hash.slice(0, 12); }
function position(xy, index) {
  point = xy;
  imageIndex = index;
  const doc = page.contentDocument;
  doc?.querySelector('.draft-pin')?.remove();
  if (xy && index != null && !editingNote) {
    const frame = doc?.getElementById(slide);
    pin(frame?.querySelectorAll('.figure')[index], xy);
  }
  $('coordinates').hidden = !point;
  $('position').textContent = point ? '画像内の位置 ' + point.map(n => (100*n).toFixed(1)+'%').join(' / ') : '';
}
function clearNote() {
  editingNote = undefined;
  quoteKind = '';
  $('noteTitle').textContent = 'コメントを追加';
  $('cancelEdit').hidden = true;
  $('add').textContent = '新規コメントを保存';
  $('quote').value = $('text').value = '';
  position(null);
}
function selectSlide(id, scroll = true) {
  const frame = project.frames.find(f => f.id === id);
  if (!frame) return;
  slide = id;
  picker.value = id;
  options($('target'), ['', ...frame.targets]);
  displaySlides();
  historyFor(frame);
  revision(frame.version);
  $('counter').textContent = (picker.selectedIndex+1)+' / '+picker.length;
  $('noteHint').textContent = id + ' のコメント。' + (directClicks ? '画像をクリックして位置を指定、数式をクリックして原式を引用できます。' : '');
  if (!directClicks) mediaChoices(page.contentDocument.getElementById(id));
  if (scroll) page.contentDocument?.getElementById(id)?.scrollIntoView({block:'start'});
  controls();
}
function selectFromFrame(element) {
  const article = element.closest('article');
  if (!article || !project.frames.some(f => f.id === article.id)) return false;
  if (picker.value !== article.id && hasNote()) {
    state('下書きのコメントを保存するか、入力を消してから移動してください。',true);
    return false;
  }
  if (picker.value !== article.id) selectSlide(article.id, false);
  return true;
}
function displaySlides() {
  for (const frame of page.contentDocument?.querySelectorAll('article') || []) {
    frame.hidden = $('single').checked && frame.id !== slide;
  }
}
$('single').onchange = () => {
  displaySlides();
  page.contentDocument?.getElementById(slide)?.scrollIntoView();
};
function navigate(event) {
  if (pending || writing() || !project || event.defaultPrevented || event.ctrlKey || event.altKey ||
      event.metaKey || event.shiftKey || event.target.closest?.('button,input,textarea,select,[contenteditable]')) return;
  if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
    event.preventDefault();
    $(event.key === 'ArrowRight' ? 'next' : 'previous').click();
  }
}
document.addEventListener('keydown',navigate);

function editComment(note) {
  editingNote = note;
  $('noteTitle').textContent = 'コメントを編集';
  $('cancelEdit').hidden = false;
  $('add').textContent = '変更を保存';
  $('text').value = note.text;
  $('quote').value = note.quote || '';
  $('target').value = note.target || '';
  position(note.point, note.image);
  $('path').textContent = '';
  $('notes').scrollTop = 0;
  controls();
  $('text').focus();
  state('コメント本文のみ変更できます。');
}
$('cancelEdit').onclick = () => {
  clearNote();
  $('target').selectedIndex = 0;
  state('編集を取り消しました。');
  controls();
};

async function changeComment(id, note, op, text) {
  const receipt = await api({action:'slide_note', id, revision:project.revision, note:note.id, op, text});
  clearNote();
  $('path').textContent = '保存先　'+receipt.path;
  await open(id);
  state({edit:'変更を保存しました。',resolve:'解決済みにしました。',reopen:'未解決に戻しました。',
    delete:'削除しました。履歴から復元できます。',restore:'削除前の状態に戻しました。'}[op]);
}
function historyFor(frame) {
  const history = $('history');
  history.replaceChildren();
  const comments = project.comments.filter(n => n.slide === frame.id);
  history.hidden = !comments.length;
  const heading = document.createElement('h2');
  heading.textContent = 'コメント履歴　' + comments.filter(n=>n.state==='open').length + '件が未解決';
  history.append(heading);
  comments.forEach((note,i) => {
    const row = document.createElement('div');
    row.className = 'record';
    row.id = 'note-' + note.id;
    row.dataset.state = note.state;
    row.tabIndex = -1;
    const label = document.createElement('small');
    const status = {open:'未解決',resolved:'解決済み',deleted:'削除済み'}[note.state];
    const stale = note.version !== frame.version || (note.target && !frame.targets.includes(note.target));
    label.textContent = (i+1) + '　' + status + (note.target ? ' · ' + note.target : '') + (stale ? ' · 版を再確認' : '');
    const message = document.createElement('p');
    message.textContent = note.text;
    const buttons = document.createElement('div');
    buttons.className = 'actions';
    const action = (op,name) => {
      const button = document.createElement('button');
      button.textContent = name;
      button.dataset.op = op;
      button.onclick = () => {
        if (pending || hasNote()) return;
        if (op === 'edit') return editComment(note);
        if (op === 'delete' && !confirm('このコメントを削除済みにしますか？ 履歴から復元できます。')) return;
        task(() => changeComment(frame.id, note, op));
      };
      buttons.append(button);
    };
    if (note.state === 'open') { action('edit','編集'); action('resolve','解決済みにする'); }
    if (note.state === 'resolved') action('reopen','未解決に戻す');
    if (note.state === 'deleted') action('restore','復元');
    else action('delete','削除');
    row.append(label,message,buttons);
    history.append(row);
  });
}

// Only the checked, script-free preview is accessible here. Use its generated
// target markers and MathML annotations. Never read the project's live DOM.
function chooseTarget(element) {
  for (let node = element; node && node.tagName !== 'ARTICLE'; node = node.parentElement) {
    const marker = node.previousElementSibling;
    if (marker?.matches('span.target') && marker.id.startsWith(slide+'.')) {
      $('target').value = marker.id.slice(slide.length+1);
      return;
    }
  }
}
function pin(container, xy, note, number) {
  if (!container) return;
  const marker = container.ownerDocument.createElement(note ? 'button' : 'span');
  marker.className = note ? 'note-pin' : 'draft-pin';
  marker.textContent = note ? number : '＋';
  marker.style.left = (xy[0]*100)+'%';
  marker.style.top = (xy[1]*100)+'%';
  if (note) {
    marker.setAttribute('aria-label','コメント '+number);
    marker.onclick = () => {
      if (pending || !selectFromFrame(marker)) return;
      $('note-'+note.id)?.focus();
    };
  }
  container.append(marker);
}
function formulaText(formula) {
  return formula.matches('math') ? formula.querySelector('annotation')?.textContent : formula.textContent;
}
function quoteFormula(formula) {
  const tex = formulaText(formula);
  if (!tex || tex.length > 2400) { state('引用する原式は2,400文字以内にしてください。',true); return; }
  chooseTarget(formula);
  position(null);
  $('quote').value = tex;
  quoteKind = 'tex';
  controls();
  state('TeX の原式を引用しました。');
}
function markImage(img, event) {
  const rect = event.target.getBoundingClientRect();
  if (!rect.width || !rect.height) return;
  chooseTarget(img.parentElement);
  const images = [...img.closest('article').querySelectorAll('img')];
  position([(event.clientX-rect.left)/rect.width,(event.clientY-rect.top)/rect.height],images.indexOf(img));
  controls();
}
// Some engines block even parent-installed handlers in a scriptless iframe.
// Offer only the current slide, and load just the chosen embedded image.
function mediaChoices(article) {
  const media = $('media'), figure = $('figure');
  const items = article?.querySelectorAll('img,math,.tex-source') || [];
  $('alternatives').hidden = !items.length;
  media.replaceChildren(new Option('画像の位置指定・数式の引用', ''));
  figure.hidden = true;
  figure.removeAttribute('src');
  figure.onclick = null;
  items.forEach((item,i) => {
    const label = item.tagName === 'IMG' ? '画像　'+item.alt : '数式　'+formulaText(item);
    media.add(new Option((i+1)+'　'+label.slice(0,80), i));
  });
  media.onchange = () => {
    const item = items[media.selectedIndex-1];
    figure.hidden = true;
    figure.removeAttribute('src');
    if (!item || pending || editingNote) return;
    if (item.tagName !== 'IMG') {
      quoteFormula(item);
      media.selectedIndex = 0;
    } else if (item.src.startsWith('data:image/')) {
      figure.src = item.src;
      figure.hidden = false;
      figure.onclick = event => { if (!pending && !editingNote) markImage(item,event); };
      state('選んだ画像でコメントの位置をクリックしてください。');
    }
  };
}
function decorate(doc) {
  const style = doc.createElement('style');
  style.textContent = [
    '.figure{display:inline-block;position:relative;max-width:100%;vertical-align:middle}',
    '.figure img{display:block}',
    directClicks ? '.figure img{cursor:crosshair}math,.tex-source{cursor:pointer}' : '.figure .note-pin{cursor:default}',
    '.note-pin,.draft-pin{position:absolute;transform:translate(-50%,-50%);border:2px solid #fff;border-radius:50%;height:28px;min-width:28px;padding:0 4px;display:grid;place-items:center;background:#126458;color:white;font:600 14px system-ui;box-sizing:border-box;cursor:pointer;box-shadow:0 1px 6px #14232455}',
    '.draft-pin{background:#ad5007;pointer-events:none}'
  ].join('');
  doc.head.append(style);
  for (const article of doc.querySelectorAll('article')) {
    const wrappers = [...article.querySelectorAll('img')].map(img => {
      const wrap = doc.createElement('span');
      wrap.className = 'figure';
      img.replaceWith(wrap);
      wrap.append(img);
      return wrap;
    });
    const frame = project.frames.find(f => f.id === article.id);
    project.comments.filter(n=>n.slide===article.id).forEach((note,i) => {
      if (note.state !== 'open' || note.version !== frame?.version || !note.point) return;
      if (Number.isInteger(note.image)) pin(wrappers[note.image],note.point,note,i+1);
      else if (wrappers.length === 1) pin(wrappers[0],note.point,note,i+1);
    });
  }
}
page.addEventListener('load', () => {
  const doc = page.contentDocument;
  if (!doc || !project) return;
  if (!writing()) {
    directClicks = false;
    doc.addEventListener('studio-probe', () => { directClicks = true; }, {once:true});
    doc.dispatchEvent(new Event('studio-probe'));
    $('alternatives').hidden = true;
    decorate(doc);
    doc.addEventListener('keydown',navigate);
    if (!hasNote()) selectSlide(picker.value);
    else displaySlides();
  }
  doc.addEventListener('click', event => {
    const link = event.target.closest('a');
    if (link) {
      event.preventDefault();
      const href = link.getAttribute('href');
      if (!href?.startsWith('#')) return;
      const target = doc.getElementById(href.slice(1));
      if (target && !writing() && selectFromFrame(target)) target.scrollIntoView();
      else if (writing() && project.ids.includes(href.slice(1))) move(href.slice(1));
      return;
    }
    if (pending || writing() || editingNote || !selectFromFrame(event.target)) return;
    const formula = event.target.closest('math,.tex-source');
    if (formula) quoteFormula(formula);
    if (event.target.tagName === 'IMG') markImage(event.target,event);
  });
});

function showReport(result) {
  const change = result.change;
  $('diff').hidden = !change;
  $('before').textContent = change?.before || '';
  $('after').textContent = change?.after || '';
  $('summary').textContent = change ? change.line + ' 行目からの変更を比較' : '';
  const affected = [...result.affected_facts, ...result.affected_prose];
  $('diagnostics').textContent = [
    ...result.diagnostics.errors, ...result.diagnostics.warnings,
    change && affected.length ? '影響するカード　'+affected.join('、') : ''
  ].filter(Boolean).join('\n');
  // The parent never inserts project markup into its DOM. Scripts, forms,
  // popups and top-level navigation stay disabled in the sandboxed document.
  page.srcdoc = '<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src \'none\';style-src \'unsafe-inline\';base-uri \'none\';form-action \'none\'">'+
    '<style>body{color:#223737;font:17px/1.92 Georgia,serif;padding:0 1rem;overflow-wrap:anywhere}pre{white-space:pre-wrap}a{color:#13665f}h1,h2,h3{line-height:1.5}</style>'+
    (result.html || '<p>診断を確認して本文を修正してください。</p>');
}
function draft() {
  // Textareas normalize CRLF. Keep the YAML and unchanged lines at either
  // end byte-for-byte, even on cards with mixed line endings.
  if (!dirty()) return card.content;
  const previous = card.content.slice(header.length).split(/(?<=\n)/);
  const next = source.value.split(/(?<=\n)/);
  let start = 0, tail = 0;
  const same = (a,b) => a.replace(/\r\n$/, '\n') === b;
  const count = Math.min(previous.length, next.length);
  while (start < count && same(previous[start], next[start])) start++;
  while (start+tail < count && same(previous.at(-1-tail),next.at(-1-tail))) tail++;
  return header + previous.slice(0,start).join('') +
    next.slice(start,next.length-tail).join('').replace(/\n/g, ending) +
    previous.slice(previous.length-tail).join('');
}
async function preview() {
  if (!card) return;
  reviewed = undefined;
  const text = source.value;
  state('検査中…');
  const result = await api({action:'preview',id:card.id,revision:card.revision,content:draft()});
  if (source.value !== text) { queuePreview(); return; }
  showReport(result);
  if (result.valid) reviewed = text;
  $('hint').textContent = result.valid ? (dirty() ? '未保存の下書き' : '保存済みの版') : '検査エラー';
  state(result.valid ? (dirty() ? '変更を確認してから保存' : '検査完了') : '検査エラー。保存できません。', !result.valid);
}
function queuePreview() {
  clearTimeout(timer);
  timer = setTimeout(() => pending ? queuePreview() : task(preview,true), 750);
}
source.addEventListener('input', () => {
  reviewed = undefined;
  $('diff').hidden = true;
  $('diagnostics').textContent = '';
  $('hint').textContent = '前回のプレビュー';
  state(dirty() ? '未保存の変更あり' : '変更なし');
  controls();
  queuePreview();
});
$('preview').onclick = () => task(preview,true);
$('save').onclick = () => task(async () => {
  if (!dirty() || source.value !== reviewed) return;
  const content = draft();
  const result = await api({action:'save',id:card.id,revision:card.revision,content});
  if (result.valid === false) {
    reviewed = undefined;
    showReport(result);
    throw Error('検査エラー。元のカードを保持しました。');
  }
  card.content = content;
  card.revision = result.revision;
  saved = source.value;
  revision(card.revision);
  $('diff').hidden = true;
  $('hint').textContent = '保存済みの版';
  state('本文を保存しました。');
});

async function inspect(id) {
  const current = await api({action:'inspect',id});
  const prefix = current.content.match(/^---\r?\n[\s\S]*?^---(?:\r?\n|$)/m);
  if (!prefix || prefix.index !== 0) throw Error('YAML の区切りを判別できません。');
  card = current;
  header = prefix[0];
  source.value = card.content.slice(header.length);
  ending = card.content.slice(header.length).match(/\r?\n/)?.[0] ||
    (header.startsWith('---\r\n') ? '\r\n' : '\n');
  saved = source.value;
  reviewed = undefined;
  picker.value = id;
  $('counter').textContent = (picker.selectedIndex+1)+' / '+picker.length;
  revision(card.revision);
  $('noteHint').textContent = id + ' の保存済みの版にコメントを追加します。';
  $('diff').hidden = true;
  $('diagnostics').textContent = '';
  $('hint').textContent = '';
  page.srcdoc = '';
  await preview();
}
async function open(selected) {
  const result = await api({action:'open'});
  project = result;
  $('title').textContent = writing() ? '原稿の編集' : 'スライドの校閲';
  $('workspace').classList.toggle('slide',!writing());
  $('editor').hidden = $('showNotes').hidden = !writing();
  $('singleLabel').hidden = $('targetLabel').hidden = $('notes').hidden = writing();
  $('closeNotes').hidden = !writing();
  $('workspace').hidden = $('toolbar').hidden = false;
  $('previewTitle').textContent = writing() ? 'プレビュー' : 'スライドと校閲履歴';
  options(picker,writing() ? result.ids : result.frames.map(f => f.id));
  if (writing()) { await inspect(selected || picker.value); return; }
  const id = result.frames.some(f => f.id === selected) ? selected : picker.value;
  selectSlide(id, false);
  page.srcdoc = result.html;
  $('hint').textContent = '読み取り専用';
  state('確認済みの版を表示中');
}
function move(id, reload = false) {
  if (!id || pending) return;
  if ((dirty() || hasNote()) && !confirm('未保存の本文とコメントを破棄して移動しますか？')) {
    picker.value = writing() ? card.id : slide;
    return;
  }
  clearNote();
  $('path').textContent = '';
  if (!writing() && !reload) { selectSlide(id); return; }
  task(async () => {
    try { if (writing()) await inspect(id); else await open(id); }
    finally { if (writing() && card) picker.value = card.id; }
  });
}
picker.onchange = () => move(picker.value);
$('previous').onclick = () => move(picker.options[picker.selectedIndex-1]?.value);
$('next').onclick = () => move(picker.options[picker.selectedIndex+1]?.value);
$('reload').onclick = () => move(picker.value,true);
$('showNotes').onclick = () => {$('notes').hidden=false;};
$('closeNotes').onclick = () => {$('notes').hidden=true;};
$('removePoint').onclick = () => { position(null); controls(); };
$('quote').oninput = () => { quoteKind=''; controls(); };
$('text').oninput = controls;
$('selection').onclick = () => {
  const selection = page.contentWindow?.getSelection();
  if (!selection || !selection.toString().trim()) { state('プレビュー内の文章を選択してください。',true); return; }
  if (!writing()) {
    const anchor = selection.anchorNode.parentElement;
    if (anchor.closest('article') !== selection.focusNode.parentElement.closest('article') || !selectFromFrame(anchor)) {
      state('同じスライドの中から選択してください。',true); return;
    }
    chooseTarget(anchor);
  }
  quoteKind = '';
  $('quote').value = selection.toString().slice(0,2400);
  controls();
  state('引用に反映しました。');
};
$('add').onclick = () => task(async () => {
  if (dirty()) return;
  const id = picker.value;
  if (editingNote) return changeComment(id, editingNote, 'edit', $('text').value);
  const response = await api({action:'note', image:imageIndex, kind:quoteKind, id, revision:writing() ? card.revision : project.revision,
    text:$('text').value, quote:$('quote').value, target:writing() ? '' : $('target').value, point:point || null});
  clearNote();
  $('path').textContent = '保存先　'+response.path;
  if (!writing()) await open(id);
  state('コメントを保存しました。');
});
window.addEventListener('beforeunload',event => {
  if (dirty() || hasNote()) {event.preventDefault();event.returnValue='';}
});
task(() => open());
