#!/usr/bin/env python3
"""Blind evaluation in fresh local v3 rooms. No model traffic without --live."""
import argparse
import json
import os
from pathlib import Path
import random
import re
import runpy
import shutil
import tempfile
import time
import uuid

suite = runpy.run_path(str(Path(__file__).with_name("test-v3-ai-routing.py")))
v3, settings = suite["V3"], suite["settings"]
CASES = {
    "校正": ("『各点で連続続である。』の重複した文字だけを削除して。結果だけを返して。", "各点で連続である。"),
    "仮定": ("命題「実数 x が x²=1 なら必ず x=1」は正しいか。誤りなら反例の数値だけを半角で答えて。", "-1"),
    "量化": ("次と同値な式を A または B 一文字で答えて。任意の実数 x に対し x より大きい実数 y がある。A: ∃y∀x x<y、B: ∀x∃y x<y。", "B"),
    "索引": ("「4章=雨、2章=風、7章=雨、6章=風」から「雨」の章番号だけを昇順・半角カンマ区切りで抽出。", "4,7"),
    "翻訳": ("For each x there is a unique y satisfying P(x,y). を数学書の日本語に訳して。", None),
    "推敲": ("大学一年生向けに「連続写像の合成は連続である」を例とともに200字以内で説明して。", None),
    "Yumark": ("次の本文で「空」を「海」に置き換え、ほかは変えず本文だけを返して。\n#:s 空\n\n$x$ と \\ref:s;", "#:s 海\n\n$x$ と \\ref:s;"),
    "整合性": ("次の原稿に現れる互いに異なる記号を登場順に重複なく半角カンマ区切りで返して。\n" + "$u$\n" + "$v$\n"*640 + "$u$\n$w$", "u,v,w"),
}
LEVELS = {"luna":["low","medium","high"],"sol":["medium","high"],"astra":["medium","high","xhigh"]}


def run_one(opts, cli, kind, model, effort):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        if cli is None:
            tool = suite["fixture"](root)
            # Exercise both exact checks and human-only scoring.
            expected = CASES[kind][1] or "synthetic example"
            tool.write_text(tool.read_text().replace('else "OK"}', 'else '+repr(expected)+'}'))
        else:
            (root/"documents").mkdir()
            tool = cli
        with v3["server"](opts.server,root/"documents",root/"state",codex=tool) as addr, v3["client"](addr) as call:
            before = settings(addr,op="model_preferences")
            settings(addr,op="set_model_preferences",base=before["revision"],fast_mode="on" if opts.fast else "off",
                     routing=dict(before["routing"],family="fixed"),
                     models=dict(default=model,effort=effort,fast=opts.fast,rules=[]))
            start = time.monotonic()
            call("ask","accepted",file=":dialogue",id="blind",message=CASES[kind][0])
            while True:
                t = call("sync","snapshot",file=":dialogue")["chat"][-1]
                if t["phase"] not in ("planning","running","synthesizing"):
                    break
                if time.monotonic()-start > opts.timeout:
                    raise TimeoutError("turn timed out")
                time.sleep(.08)
            ok = t["phase"]=="done" and t.get("model")==model and t.get("effort")==effort and bool(t.get("fast"))==opts.fast
            if not ok:
                raise RuntimeError("failed or unexpected model, effort or speed")
            return t["reply"].strip(), round((time.monotonic()-start)*1000), t.get("input_tokens",0)+t.get("output_tokens",0)


def configurations(opts,cli):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        if cli is None:
            cli = suite["fixture"](root)
        else:
            (root/"documents").mkdir()
        with v3["server"](opts.server,root/"documents",root/"state",codex=cli) as addr:
            rows = settings(addr,"model_catalog",op="model_catalog")["options"]
    for family, levels in LEVELS.items():
        listed = {}
        for row in rows:
            match = re.fullmatch(r"gpt-([0-9]{1,3})(?:\.([0-9]{1,3}))?-"+family, row["model"])
            if match and (not opts.fast or row.get("supports_fast")):
                listed[tuple(map(int,match.groups("0")))] = row
        if listed:
            row = listed[max(listed)]
            for effort in levels:
                if effort in row.get("efforts",[]):
                    yield row["model"], effort


def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("server",type=Path)
    ap.add_argument("out",type=Path,help="New private results folder")
    ap.add_argument("--live",action="store_true",help="Send synthetic exercise prompts to the signed-in Codex provider. Consumes quota.")
    ap.add_argument("--fast",action="store_true")
    ap.add_argument("--timeout",type=int,default=300)
    ap.add_argument("--case",choices=list(CASES),action="append")
    ap.add_argument("--limit",type=int,default=64)
    opts=ap.parse_args()
    opts.server=opts.server.resolve(strict=True)
    cli=Path(shutil.which("codex") or "codex").resolve(strict=True) if opts.live else None
    grid=list(configurations(opts,cli))
    runs=[(kind,m,e) for kind in (opts.case or list(CASES)) for m,e in grid]
    random.SystemRandom().shuffle(runs)
    if not runs or opts.limit < 1:
        ap.error("No supported combinations")
    opts.out.mkdir(mode=0o700)
    failed=0
    with (opts.out/"blind.jsonl").open("x") as blind,(opts.out/"key.jsonl").open("x") as key:
        for kind,model,effort in runs[:opts.limit]:
            uid=uuid.uuid4().hex[:12]
            entry=dict(id=uid,case=kind,model=model,effort=effort,fast=opts.fast,live=opts.live)
            try:
                reply,elapsed,usage=run_one(opts,cli,kind,model,effort)
                expected=CASES[kind][1]
                entry["tokens"] = usage
                entry.update(ms=elapsed,exact=None if expected is None else expected==reply)
                if entry["exact"] is False:failed+=1
                print(json.dumps(dict(id=uid,case=kind,input=CASES[kind][0],answer=reply),ensure_ascii=False),file=blind,flush=True)
            except Exception as exc:
                entry["error"]=type(exc).__name__
                failed+=1
            print(json.dumps(entry,ensure_ascii=False),file=key,flush=True)
    print("live" if opts.live else "synthetic wiring only",len(runs[:opts.limit]),"cases;",failed,"errors or exact mismatches. null = manual review.")
    if failed:raise SystemExit(1)


if __name__=="__main__":
    os.umask(0o077)
    main()
