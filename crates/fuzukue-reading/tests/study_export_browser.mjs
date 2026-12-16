// Node + local Chrome, no WebDriver, network listener or persistent profile.
import {spawn} from 'node:child_process';
import {writeFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
import {resolve} from 'node:path';
import assert from 'node:assert/strict';

const chrome = spawn(process.argv[2], [
  '--headless','--disable-crashpad-for-testing','--disable-breakpad','--disable-gpu','--disable-background-networking','--disable-sync',
  '--disable-extensions','--no-first-run','--no-default-browser-check','--disable-component-update',
  '--host-resolver-rules=MAP * ~NOTFOUND','--remote-debugging-pipe',
  '--user-data-dir='+resolve('profile'),'about:blank'
],{env:{...process.env,HOME:resolve('.')},stdio:['ignore','ignore','inherit','pipe','pipe']});
let seq = 0, buffer = '', sessionId;
const pending = new Map(), errors = [];
chrome.on('exit',(code,signal) => { for(const {reject} of pending.values()) reject(Error('Chrome exit '+code+' '+signal)); });
const timeout = setTimeout(() => { chrome.kill(); throw Error('browser timed out during '+[...pending.values()].map(v=>v.method)+' errors '+errors) },30000);
function send(method,params={},sessionId) {
  return new Promise((resolve,reject) => {
    const id = ++seq;
    pending.set(id,{resolve,reject,method});
    chrome.stdio[3].write(JSON.stringify({id,method,params,sessionId})+'\0');
  });
}
chrome.stdio[4].setEncoding('utf8');
chrome.stdio[4].on('data',chunk => {
  buffer += chunk;
  while (buffer.includes('\0')) {
    const end = buffer.indexOf('\0');
    const msg = JSON.parse(buffer.slice(0,end));
    buffer = buffer.slice(end+1);
    if (msg.id) {
      const {resolve,reject} = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.error) reject(Error(msg.error.message)); else resolve(msg.result);
    }
    if (msg.method === 'Page.javascriptDialogOpening') { errors.push(msg.params.message); call('Page.handleJavaScriptDialog',{accept:false}); }
    if (msg.method === 'Runtime.exceptionThrown') errors.push(msg.params.exceptionDetails.exception?.description);
    if (msg.method === 'Network.requestWillBeSent' && /^https?:/.test(msg.params.request.url))
      errors.push(msg.params.request.url);
  }
});
const call = (method,params) => send(method,params,sessionId);
async function evaluate(expression) {
  const {result,exceptionDetails} = await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
  if (exceptionDetails) throw Error(exceptionDetails.exception?.description || exceptionDetails.text);
  return result.value;
}
async function open(file) {
  const url = pathToFileURL(resolve(file)).href;
  await call('Page.navigate',{url});
  for (let n=0;n<80;n++) {
    await new Promise(r => setTimeout(r,50));
    if (await evaluate("location.href === "+JSON.stringify(url)+" && !!document.querySelector('#list option')")) return;
  }
  throw Error('reader failed to load '+file+' '+errors.join('\n'));
}
async function capture(width,height) {
  await call('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});
  assert.ok(await evaluate("document.documentElement.scrollWidth<=innerWidth && document.querySelector('#lesson').clientHeight>50"));
  const {data} = await call('Page.captureScreenshot',{format:'png'});
  await writeFile('reader-'+width+'.png',Buffer.from(data,'base64'));
}
try {
  const {targetId} = await send('Target.createTarget',{url:'about:blank'});
  ({sessionId} = await send('Target.attachToTarget',{targetId,flatten:true}));
  for (const name of ['Runtime','Page','Network']) await call(name+'.enable');
  await open('lesson.html');
  await capture(1440,900);
  await capture(420,900);
  await evaluate(String.raw`
    const el = s => document.querySelector(s), click = s => el(s).click();
    const press = text => [...document.querySelectorAll('button')].find(b => b.textContent===text).click();
    function check(x,msg) { if (!x) throw Error(msg) }
    function type(s,value) { const e=el(s); e.value=value; e.dispatchEvent(new Event('input')) }
    check(document.querySelectorAll('#lesson .help').length === 4,'all aliases');
    el('.help').focus();
    check(!el('#tip').hidden,'definition');
    click('#terms'); check(!el('.help'),'toggle'); click('#terms');
    click('#sync'); click('#next');
    check(el('#sourceList').value==='0' && el('#list').value==='1','independent');
    check(!el('#tabs').textContent.includes('対訳'),'missing translation');
    click('#prev'); click('#sync'); click('#swap');
    const r = document.createRange(); r.selectNodeContents(el('#lesson .prose'));
    getSelection().removeAllRanges(); getSelection().addRange(r);
    click('#highlight'); check(el('mark'),'highlight');
    press('メモ'); type('textarea','PRIVATE_SENTINEL');
    click('#edit'); press('複製'); click('#undo'); click('#redo');
    check(el('#list').length === 3,'duplicate');
    press('↑ 前へ'); type('textarea','Draft < & text');
    press('図版'); press('四角'); press('矢印'); press('＋ 文字');
    type('textarea','Native text'); press('太字'); press('中央');
    click('#edit');
    const collected = {};
    const create = URL.createObjectURL, blobs = {};
    URL.createObjectURL = blob => { const url=create(blob); blobs[url]=blob; return url };
    HTMLAnchorElement.prototype.click = function() {collected[this.download] = this.href};
    click('#save'); click('#snapshot'); click('#markdown'); click('#files .close');
    click('#share'); check(!el('#checks input').checked,'opt-in');
    click('#checks input'); click('#pptx');
    click('#share'); click('#checks input'); click('#handout');
    window.print = () => {};
    click('#share'); click('#checks input'); click('#print');
    check(el('#paper').textContent.includes('Draft') && !el('#paper').textContent.includes('PRIVATE_SENTINEL'),'print allowlist');
  `);
  for (const name of ['private.study.md','private.study.html','lecture.pptx','lecture.html']) {
    const url = await evaluate('collected['+JSON.stringify(name)+']');
    assert.ok(url?.startsWith('blob:'),name);
    const payload = await evaluate('new Promise(r => { const f=new FileReader(); f.onload=()=>r(f.result); f.readAsDataURL(blobs['+JSON.stringify(url)+']); })');
    await writeFile(name,Buffer.from(payload.split(',')[1],'base64'));
  }
  const pdf = await call('Page.printToPDF',{preferCSSPageSize:true,printBackground:true});
  await writeFile('lecture.pdf',Buffer.from(pdf.data,'base64'));
  await open('private.study.html');
  assert.equal(await evaluate("document.querySelectorAll('.item').length"),3);
  await evaluate("document.querySelector('#next').click()");
  await evaluate("[...document.querySelectorAll('button')].find(b=>b.textContent==='メモ').click()");
  assert.equal(await evaluate("document.querySelector('textarea').value"),'PRIVATE_SENTINEL');
  assert.deepEqual(errors,[]);
} finally {
  clearTimeout(timeout);
  chrome.kill();
}
