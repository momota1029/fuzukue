#!/usr/bin/env node
// Run with node --test scripts/test-tex-layout.mjs. No browser or packages required.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {test} from "node:test";
import {runInNewContext} from "node:vm";

const html = readFileSync(new URL("./tex-layout.html", import.meta.url), "utf8");
const code = html.match(/<script id="layout-model">([\s\S]+?)<\/script>/)[1];
const layout = runInNewContext(code + "\nLayout", Object.create(null));
function edit(source, changes) {
    const input = layout.read(source);
    const result = layout.build(input.doc, {...input.values, ...changes}, input);
    return input.source === null ? result.call : layout.manuscript(input.doc, result, input);
}

test("display breaks and dictionary selection stay local and preserve the body", () => {
    for (const doc of ["amsart", "article", "jsarticle"]) {
        const body = "\n...\n\nEvery nonempty set.\n";
        const edited = edit(doc + "(manuscript::get())" + body,
                            {display_breaks:"yumark", hyphen_patterns:"ams"});
        const parsed = layout.read(edited);
        assert.equal(parsed.values.display_breaks, "yumark");
        assert.equal(parsed.values.hyphen_patterns, "ams");
        assert.ok(edited.endsWith(body));
        const result = layout.build(doc, parsed.values, parsed);
        assert.deepEqual([...result.personal], ["display_breaks", "hyphen_patterns"]);
        assert.equal(edit(edited, {}), edited);
    }
});

test("AMS annotation spacing can be changed independently of optical text options", () => {
    const original = 'amsart(microtype=true, tags="right", manuscript::get())\n...\n\n$$ underbrace(x+y,text=n) $$';
    const next = edit(original, {mathtools:"true"});
    assert.equal(layout.read(next).values.mathtools, "true");
    assert.equal(edit(next, {mathtools:"false"}), original);
    assert.equal(layout.initial("article").mathtools, undefined);
    const urls = edit(original, {xurl:"true"});
    assert.equal(layout.read(urls).values.xurl, "true");
    assert.equal(edit(urls, {xurl:"false"}), original);
    assert.equal(layout.initial("article").xurl, undefined);
});

test("Japanese AMS spacing changes neither the manuscript body nor a JS article", () => {
    const suffix = "\r\n...\r\n\r\n区間 $ I $ を取る。";
    const original = 'amsart(japanese="platex", tags="right", manuscript::get())' + suffix;
    const next = edit(original, {japanese:"uplatex"});
    assert.equal(next, original.replace("platex", "uplatex"));
    assert.equal(edit(next, {japanese:"auto"}), 'amsart(tags="right", manuscript::get())' + suffix);
    assert.equal(layout.initial("jsarticle").japanese, undefined);
    assert.equal(layout.initial("article").japanese, undefined);
    const sample = layout.build("amsart", {...layout.initial("amsart"), japanese:"platex"});
    assert.match(layout.manuscript("amsart",sample), /実数直線/);
});

test("every preset reads back with the same parameters and no redundant defaults", () => {
    for (const doc of Object.keys(layout.classes)) {
        const start = layout.initial(doc);
        const name = doc === "article.cls" ? "article" : doc;
        assert.equal(layout.build(doc, start).call, name + "(manuscript::get())");
        for (const [label, example] of layout.presets(doc)) {
            const values = {...start};
            for (const [key, value] of Object.entries(example)) values[key] = String(value);
            const result = layout.build(doc, values);
            const text = layout.manuscript(doc, result);
            const parsed = layout.read(text);
            assert.equal(parsed.doc, doc);
            assert.deepEqual({...parsed.values}, values, label);
            assert.equal(edit(text, {}), text);
        }
    }
});

test("the article import distinguishes the standard class from the existing grid", () => {
    const text = "\uFEFFuse std::mark::js::*\r\narticle(size=11, margin=23, manuscript::get())\r\n...\r\nText.";
    const doc = layout.read(text);
    assert.equal(doc.doc, "article.cls");
    assert.equal(doc.values.stock, "letter");
    assert.equal(doc.values.lmodern, "false");
    assert.equal(doc.values.chars, undefined);
    assert.equal(edit(text,{lmodern:"true"}),text.replace("manuscript", "lmodern=true, manuscript"));
    assert.equal(layout.read(text.replace("js::*", "js::{*, article}")).doc, "article.cls");
    assert.equal(layout.read(text.replace("js::*", "article::*")).doc, "article");
    assert.throws(()=>layout.read(text.replace("js::*", "js::*\nuse std::mark::article::*")));
    assert.ok(layout.validate(doc.doc, {...doc.values,size:"14"}));
    assert.ok(layout.validate("xearticle", {...layout.initial("xearticle"), size:"9"}));
});

test("class-specific page penalties and local line choices stay distinct", () => {
    const ams = layout.initial("amsart");
    assert.equal(ams.layout, "tex");
    assert.equal(ams.display_widow_penalty, "50");
    assert.equal(layout.initial("article").layout, "yumark");
    assert.equal(layout.initial("article").display_widow_penalty, "10000");
    const js = layout.initial("jsarticle");
    assert.equal(js.club_penalty, "150");
    assert.equal(js.layout, undefined);
    const fields = {...ams, page_breaks:"yumark", broken_penalty:"250", tolerance:"600", hyphen_limit:"2"};
    assert.deepEqual({...layout.effective("amsart", fields)}, {lines:"TeX 式", pages:"Yumark 式"});
    const result = layout.build("amsart", fields);
    assert.deepEqual([...result.registers], ["\\brokenpenalty=250", "\\tolerance=600"]);
    assert.deepEqual([...result.personal], ["page_breaks", "hyphen_limit"]);
});

test("new options wrap a long Japanese call like the desktop editor", () => {
    const src = 'use std::mark::jlreq::*\r\nwrite_japanese(running="日英の組版", chars=35, leading=19, indent=2, manuscript::get())\r\n...\r\n本文';
    const next = edit(src, {hyphen_limit: "2"});
    assert.equal(next, src.replace(", manuscript", ",\r\n    hyphen_limit=2,\r\n    manuscript"));
    assert.equal(edit(next, {lmodern: "true"}), next.replace("manuscript", "lmodern=true,\r\n    manuscript"));
});

test("change just the number across CRLF, a BOM and other nested settings", () => {
    const source = '\uFEFFuse std::mark::js::*\r\n// Keep.\r\njsarticle(\r\n' +
        '    left_head = "a, b) \\"Q\\"", display_spacing=(1.0, 2.0, 3.0),\r\n' +
        '    size  =  11,\r\n    manuscript::get()\r\n)\r\n\r\n...\r\n\r\n日本語と size  =  11\r\n';
    assert.equal(edit(source, {size:"12"}), source.replace("=  11", "=  12"));
    const out = edit(source, {hyphen_limit:"1"});
    assert.equal(out, source.replace("manuscript::get()", "hyphen_limit=1,\r\n    manuscript::get()"));
    assert.equal(edit(out, {}), out);
});

test("an explicit value wins over a shorthand in either order", () => {
    for (const args of ["microtype=true, expansion=false", "expansion=false, microtype=true"]) {
        const source = "amsart(" + args + ", hyphen_pages=true, manuscript::get())";
        const input = layout.read(source);
        assert.equal(input.values.broken_penalty, "0");
        assert.equal(input.values.protrusion, "true");
        assert.equal(input.values.expansion, "false");
        const adjusted = edit(source, {broken_penalty:"250", expansion:"true"});
        assert.equal(adjusted, source.replace("hyphen_pages=true", "broken_penalty=250")
                                     .replace("expansion=false", "expansion=true"));
        const off = edit(adjusted, {broken_penalty:"10000", protrusion:"false"});
        const check = layout.read(off).values;
        assert.equal(check.expansion, "true");
        assert.equal(check.protrusion, "false");
        assert.equal(check.broken_penalty, "10000");
    }
});

test("line_balance keeps independent values, including zero", () => {
    const source = 'amsart(line_breaks="yumark", balance=line_balance(line=0, hyphen=4000), manuscript::get())';
    const result = edit(source, {consecutive:"15000"});
    assert.equal(result, source.replace("4000)", "4000, consecutive=15000)"));
    const reset = edit(result, {consecutive:"650", hyphen:"100", line:"100"});
    assert.match(reset, /balance=line_balance \{\}/);
    assert.equal(layout.read(reset).values.hyphen, "100");
});

test("reject ambiguous calls and invalid combinations without returning an incomplete draft", () => {
    for (const args of [
        "hyphen_limit=-2", "hyphen_limit=10001", "broken_penalty=-10000", "line_penalty=10001",
        "pretolerance=-2", "tolerance=1.25", "leading=11.5", "leading=0.5", "size=13",
        "tolerance=300,tolerance=400", "size=size_of(10)", "size=Infinity", "size=1e2",
        'page_breaks="custom"', "balance=line_balance(line=-1)", "balance=line_balance(foo=10)",
        "size=9, // comment\nmargin=12", "size=10)", "size=10, unclosed=(1, 2"
    ]) {
        assert.throws(() => layout.read("amsart(" + args + ", manuscript::get())"), args);
    }
    for (const bad of [
        "article(lines=60, manuscript::get())", "article(indent=42, chars=4, manuscript::get())",
        'jsarticle(stock="a6", margin=60.0, manuscript::get())',
        "amsart(manuscript::get())\namsart(manuscript::get())\n...\n",
        "amsart(other())", "text\n...\namsart(manuscript::get())"
    ]) assert.throws(() => layout.read(bad), bad);
});

test("pasted TeX changes only named registers, with the last value in effect", () => {
    for (const doc of Object.keys(layout.classes)) {
        const base=layout.initial(doc);
        const regs=layout.fields(doc).filter(f=>f.reg);
        assert.equal(regs.length,14);
        const paste=regs.map(f=>"\\"+f.reg+" "+f.min).join("")+
            "\r\n\\brokenpenalty = +0250\\relax % \\tolerance=1\r\n\\tolerance600";
        const {values,updates}=layout.readRegisters(doc,base,paste);
        assert.equal(updates.length,14);
        assert.equal(values.broken_penalty,"250");
        assert.equal(values.tolerance,"600");
        assert.equal(base.tolerance,"200");
        const call=layout.build(doc,values).call;
        assert.deepEqual(layout.read(call,"",doc).values,values);
    }
    const old=layout.read('amsart(layout="yumark", hyphen_pages=true, hyphen_limit=2, manuscript::get())');
    const next=layout.readRegisters(old.doc,old.values,"\\brokenpenalty=10000");
    assert.equal(layout.build(old.doc,next.values,old).call,old.call.replace("true","false"));
});
test("AMS captions use TeX points in a mixed paste and preserve independent page settings", () => {
    const old=layout.read('amsart(page_breaks="yumark", manuscript::get())');
    const paste=String.raw`\captionindent=2pc\tolerance=600
\setlength{\abovecaptionskip}{7.5pt}\belowcaptionskip 0pt
\captionindent 1.5pc\relax`;
    const {values,updates}=layout.readRegisters(old.doc,old.values,paste);
    assert.equal(updates.length,4);
    assert.equal(values.page_breaks,"yumark");
    const result=layout.build(old.doc,values,old);
    assert.deepEqual([...result.registers],["\\setlength{\\captionindent}{18pt}",
        "\\setlength{\\abovecaptionskip}{7.5pt}","\\setlength{\\belowcaptionskip}{0pt}",
        "\\tolerance=600"]);
    assert.deepEqual({...layout.read(result.call).values},{...values});
    assert.throws(()=>layout.readRegisters("article",layout.initial("article"),paste));
    for(const bad of ["\\captionindent=10", "\\belowcaptionskip=1pt plus 1pt",
        "\\setlength{\\abovecaptionskip}{\\dimexpr 2pt}", "\\captionindent=11pc",
        "\\setlength{\\tolerance}{1pt}", "\\abovecaptionskip=2cm"])
        assert.throws(()=>layout.readRegisters("amsart",old.values,bad));
    assert.throws(()=>layout.build("amsart",{...values,margin:"80",paper:"a4",caption_indent:"80"}));
});

test("AMS float gaps distinguish fixed, zero and inherited lengths",()=>{
    const base=layout.initial("amsart");
    const source='amsart(\r\n    in_text_sep=12, text_float_sep=8,\r\n    tags="right", float_sep=0, manuscript::get())\r\n\r\n...\r\nBody.';
    const initial=layout.read(source);
    assert.equal(layout.build("amsart",initial.values,initial).registers.length,3);
    const reset=edit(source,{in_text_sep:"-1",text_float_sep:"-1",float_sep:"-1"});
    assert.equal(reset,'amsart(\r\n    tags="right", manuscript::get())\r\n\r\n...\r\nBody.');
    const {values}=layout.readRegisters("amsart",base,"\\intextsep=1pc \\textfloatsep 15pt \\floatsep=0pt");
    const result=layout.build("amsart",values);
    assert.deepEqual([...result.registers],["\\setlength{\\intextsep}{12pt}",
        "\\setlength{\\textfloatsep}{15pt}","\\setlength{\\floatsep}{0pt}"]);
    assert.deepEqual({...layout.read(result.call).values},{...values});
    assert.throws(()=>layout.build("amsart",{...base,in_text_sep:"-0.1"}));
    assert.throws(()=>layout.readRegisters("amsart",base,"\\intextsep=-1pt"));
    assert.throws(()=>layout.readRegisters("jsarticle",layout.initial("jsarticle"),"\\floatsep=6pt"));
});

test("one invalid TeX command cancels the entire paste", () => {
    const base=layout.initial("amsart");
    for (const suffix of ["\\foo=1","\\brokenpenalty=10001","\\clubpenalty -10000",
        "\\widowpenalty=10pt","\\tolerance=1.5","{\\tolerance=200}","\\pretolerance=\\n",
        "\\linepenalty=30*2","\\tolerance=1 2","\\linepenalty=200\\relaxfoo",
        "\\linepenalty=10\\iftrue", "\\tolerance=100000\\tolerance=500"]) {
        assert.throws(()=>layout.readRegisters("amsart",base,"\\tolerance=900\n"+suffix),/2 行目/);
        assert.equal(base.tolerance,"200");
    }
    assert.throws(()=>layout.readRegisters("amsart",base,"% \\tolerance=250"));
});

test("text area measurements use the units of the class", () => {
    const label = (doc, key) => layout.fields(doc).find(f => f.key === key).label;
    for (const doc of ["amsart", "jsarticle", "ltjsbook", "xearticle"]) {
        assert.match(label(doc,"size"), /（pt）$/);
    }
    for (const [doc,key] of [["article","size"],["article","indent"],["write_japanese","em"]]) {
        assert.match(label(doc,key), /（bp）$/);
        assert.match(label(doc,"leading"), /（bp）$/);
    }
    assert.match(label("write_japanese","indent"), /全角/);
});

test("the Fuzukue template retains its running title and uses character units", () => {
    const original = readFileSync(new URL("../crates/fuzukue/src/v3/document.yu", import.meta.url), "utf8");
    const input = layout.read(original);
    assert.equal(input.doc, "write_japanese");
    assert.equal(input.values.indent, "1");
    assert.equal(edit(original, {}), original);
    const revised = edit(original, {em:"11", chars:"35", lines:"34", leading:"19", indent:"2", lmodern:"true"});
    assert.ok(revised.includes('running="新しい原稿"'));
    assert.ok(revised.includes("lmodern=true"));
    assert.equal(revised.split("...")[1], original.split("...")[1]);
    const active = layout.read(revised);
    assert.equal(active.values.english, "false");
    assert.equal(active.values.em, "11");
    for (const wrong of [{chars:"59"}, {lines:"57"}, {leading:"12"}, {indent:"35"}]) {
        assert.throws(()=>edit(revised,wrong));
    }
    assert.throws(()=>layout.read("write_japanese(em=11, -- comment\nmanuscript::get())"));
});
