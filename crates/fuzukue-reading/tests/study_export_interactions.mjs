// Exercise the actual inline handlers when this host cannot start a browser.
// Minimal DOM doubles only. Layout, input events and print are browser checks.
import {readFileSync,writeFileSync} from 'node:fs';
import {createHash,randomUUID} from 'node:crypto';
import {runInNewContext} from 'node:vm';
import assert from 'node:assert/strict';

class Element {
  constructor(tag) {
    this.tag = tag;
    this.children = [];
    this.dataset = {};
    this.style = {setProperty(){}};
    this.classList = {add(){},toggle(){}};
  }
  set textContent(value) { this.children = [value]; }
  get textContent() { return this.children.map(x => typeof x === 'string' ? x : x.textContent).join(''); }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.children = nodes; }
  get outerHTML() { return '<'+this.tag+'>'+this.textContent.replaceAll('&','&amp;').replaceAll('<','&lt;')+'</'+this.tag+'>'; }
  get firstChild() { return this.children[0]; }
  setAttribute(k,v) { this[k] = String(v); }
  querySelectorAll(tag) {
    const nodes = [];
    for (const child of this.children) if (child instanceof Element) {
      if (child.tag === tag) nodes.push(child);
      nodes.push(...child.querySelectorAll(tag));
    }
    return nodes;
  }
  closest() { return this; }
  contains(element) { return this === element; }
  getBoundingClientRect() { return {width:500,height:300}; }
  setPointerCapture() {}
  hasPointerCapture() { return true; }
  add(opt) { this.append(opt); }
  replaceWith() {}
  showModal() {}
  close() {}
  click() {
    if (this.download) files.set(this.download,this.href);
    else this.onclick();
  }
}
const html = readFileSync('lesson.html','utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)[1];
assert.ok(html.includes("sha256-"+createHash('sha256').update(script).digest('base64')));
const data = html.match(/<script [^>]*id="data"[^>]*>(.*?)<\/script>/s)[1];
const files = new Map(), saved = new Map();
function start(embedded = '') {
  const ids = Object.fromEntries([...html.matchAll(/<(\w+) [^>]*?id="(\w+)"/g)].map(([,tag,id]) => [id,new Element(tag)]));
  ids.data.textContent = data;
  ids.data.dataset.key = 'fixture';
  ids.state.textContent = embedded;
  const template = {
    cloneNode:()=>template,querySelector:selector=>ids[selector.slice(1)],
    get outerHTML() { return ids.state.textContent; }
  };
  const document = {
    documentElement:{cloneNode:()=>template,dataset:{}},
    querySelector:()=>new Element('style'),
    createRange:()=>({selectNodeContents(){},setEnd(){},toString:()=>''}),
    getElementById:id=>ids[id],createElement:tag=>new Element(tag),
    createElementNS:(_,tag)=>new Element(tag),addEventListener(){},querySelectorAll:()=>[]
  };
  const sandbox = {
    Node:{ELEMENT_NODE:1},
    getSelection:() => {
      const box = ids.lesson.querySelectorAll('div').find(el => el.dataset.field === 'lecture');
      box.nodeType = 1;
      return {rangeCount:1,getRangeAt:()=>({startContainer:box,endContainer:box,toString:()=>box.textContent})};
    },
    document,window:{print(){}},Option:Element,matchMedia:()=>({matches:false}),structuredClone,
    localStorage:{getItem:key=>saved.get(key),setItem:(key,value)=>saved.set(key,value)},
    URL:{createObjectURL:blob=>blob},Blob,TextEncoder,setTimeout(){},crypto:{randomUUID}
  };
  runInNewContext(script,sandbox);
  return ids;
}
function press(box,text) {
  const b = box.querySelectorAll('button').find(x => x.textContent === text);
  assert.ok(b,text);
  b.click();
}
function type(box,text) {
  const field = box.querySelectorAll('textarea')[0];
  field.value = text; field.oninput(); field.onblur();
}
const ui = start();
assert.equal(ui.lesson.querySelectorAll('button').length,4);
ui.terms.click(); assert.equal(ui.lesson.querySelectorAll('button').length,0);
ui.terms.click();
ui.sync.click(); ui.next.click();
assert.equal(ui.sourceList.value,0);
assert.ok(!ui.tabs.textContent.includes('対訳'));
ui.prev.click(); ui.sync.click();
ui.highlight.click();
assert.ok(ui.lesson.querySelectorAll('mark').length > 0);
press(ui.tabs,'メモ'); type(ui.lesson,'PRIVATE_SENTINEL');
ui.edit.click(); press(ui.lesson,'複製');
assert.equal(ui.list.children.length,3);
ui.undo.click(); assert.equal(ui.list.children.length,2);
ui.redo.click(); press(ui.lesson,'↑ 前へ'); type(ui.lesson,'Draft < & text');
press(ui.tabs,'図版');
press(ui.lesson,'矢印'); press(ui.lesson,'＋ 文字'); type(ui.lesson,'Native text');
press(ui.lesson,'中央');
function drag(resize) {
  const arrow = ui.lesson.querySelectorAll('div').find(el => el.onpointerdown);
  arrow.onpointerdown({target:{classList:{contains:()=>resize}},clientX:0,clientY:0,preventDefault(){}});
  arrow.onpointermove({clientX:50,clientY:30});
  arrow.onlostpointercapture();
}
drag(false); drag(true);
const restored = start();
assert.equal(restored.lesson.querySelectorAll('svg').length,1);
assert.ok(restored.lesson.textContent.includes('Native text'));
restored.markdown.click();
restored.share.click();
const boxes = restored.checks.querySelectorAll('input');
assert.equal(boxes.length,3);
assert.ok(boxes.every(box => !box.checked));
boxes[0].checked = true;
restored.pptx.click();
restored.handout.click();
const handout = await files.get('lecture.html').text();
assert.ok(handout.includes('Native text'));
assert.ok(!/PRIVATE_SENTINEL|same post|内部演習|<script/.test(handout));
restored.print.click();
assert.ok(restored.paper.textContent.includes('Draft < & text'));
assert.ok(!/PRIVATE_SENTINEL|same post|内部演習/.test(restored.paper.textContent));
restored.snapshot.click();
const embedded = (await files.get('private.study.html').text()).split('\n').slice(1).join('\n');
assert.ok(!embedded.includes('<'));
const arrow = JSON.parse(embedded).pages[0].objects[0];
assert.deepEqual([arrow.x,arrow.y,arrow.w,arrow.h],[16,16,42,30]);
saved.clear();
const reopened = start(embedded);
assert.equal(reopened.lesson.querySelectorAll('svg').length,1);
reopened.next.click(); press(reopened.tabs,'講義');
assert.ok(reopened.lesson.querySelectorAll('mark').length > 0);
press(reopened.tabs,'メモ');
assert.equal(reopened.lesson.querySelectorAll('textarea')[0].value,'PRIVATE_SENTINEL');
for (const path of ['private.study.md','lecture.pptx'])
  writeFileSync(path,new Uint8Array(await files.get(path).arrayBuffer()));
