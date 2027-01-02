#!/usr/bin/env python3
"""Replay a fixed, synthetic workload through the public v3 wire protocol."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

V3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
MODELS = runpy.run_path(str(Path(__file__).with_name("test-v3-models.py")))
settings = MODELS["settings"]
FAKE = r'''#!/usr/bin/env python3
from pathlib import Path
import json,sys
folder=Path(__file__).parent
args=sys.argv[1:]
if args==["exec","--help"]: print("--sandbox <MODE>");sys.exit()
if args[0]=="app-server":
    for line in sys.stdin:
        r=json.loads(line)
        if "id" not in r: continue
        assert "PrivateMarker" not in line
        method=r["method"]
        out={}
        if method=="model/list":
            out={"data":json.loads((folder/"catalog").read_text())}
        if method=="account/rateLimits/read":
            out={"ordinaryUsageAllowed":True,"rateLimits":{"primary":{"usedPercent":int((folder/"quota").read_text())}}}
        print(json.dumps(dict(id=r["id"],result=out)),flush=True)
    sys.exit()
assert args[0]=="exec",args
pkt=json.loads(sys.stdin.read().splitlines()[-1])
s=pkt["stage"]["phase"]
msg=pkt["input"]["message"]
model=args[args.index("--model")+1]
tier=[json.loads(a.split("=")[1]) for a in args if a.startswith("service_tier=")]
assert len(tier)==1, tier
with (folder/"log").open("a") as log:
    print(s,model,tier[0],file=log)
if s=="worker":
    assert model.endswith("sol") and args[args.index("--sandbox")+1]=="read-only"
    out={"report":"investigated"}
elif s=="inspect":
    assert model.endswith("astra") and "features.shell_tool=false" in args and not any("mcp_servers" in a for a in args)
    passed="fixed" in json.loads(msg)["candidate"]
    out={"approved":passed,"findings":"" if passed else "repair math"}
elif s=="revise":
    assert model.endswith("astra") and "features.shell_tool=false" in args
    out={"text":"...\n\n#:intro fixed\n\n$n$"}
else:
    assert s in ("plan","act")
    if msg=="続けて":
        h=json.dumps(pkt["input"]["history"],ensure_ascii=False)
        assert "先頭" in h and "末尾" in h and "重要な方針" in h and "/ai pin" not in h
    if msg=="確認用": assert "PrivateMarker" not in str(pkt)
    out={"reply":"先頭"+"あ"*36000+"末尾" if msg=="反例は？" else "OK"}
    if s=="plan":out["tasks"]=[]
    else:
        out["edits"]=[dict(path="manuscript.yu",text="...\n\n#:intro $n")] if msg=="第3章を全面改訂" else []
print(json.dumps(out,ensure_ascii=False))
'''

def row(id):
    return dict(model=id, inputModalities=["text","image"],
                supportedReasoningEfforts=[dict(reasoningEffort=e) for e in
                 ("low","medium","high","xhigh","max","ultra","persistent")],
                serviceTiers=[dict(id="priority")]+([dict(id="ultrafast")] if id.endswith("sol") else []))


def fixture(folder):
    (folder/"documents").mkdir()
    cli=folder/"mock"
    cli.write_text(FAKE)
    cli.chmod(0o700)
    (folder/"quota").write_text("27")
    (folder/"catalog").write_text(json.dumps([row("gpt-"+m) for m in
        ("6.1-sol","6.3-astra","6-luna","6.10-sol","6.9-sol","6.1-terra","6.2-astra")]))
    return cli


def policy(addr,**options):
    current=settings(addr,op="model_preferences")
    routing=dict(current["routing"],family="auto")
    routing.update(options)
    out=settings(addr,op="set_model_preferences",base=current["revision"],fast_mode="auto",routing=routing,
                 models=dict(default="gpt-6.3-astra",effort="xhigh",fast=True,rules=[]))
    assert out["routing"]==routing
    return out


def main(bin):
    with tempfile.TemporaryDirectory() as d:
        folder=Path(d).resolve()
        cli=fixture(folder)
        counter=0
        def ask(msg,expect="",effort="",fast=None,app=None,**extra):
            nonlocal counter
            counter+=1
            key="ask-"+str(counter)
            file=V3["FILE"] if app else ":dialogue"
            if app:
                snap=call("sync","snapshot",file=file,app_id=app)
                extra.update(app="-- skill: PrivateMarker\n",scope=dict(app_id=app,known=snap["known"],selected=[]))
            call("ask","accepted",file=file,id=key,message=msg,**extra)
            t=V3["until_complete"](call,key,file,app_id=app or "")["chat"][-1]
            assert t["phase"] in ["done","proposed"],str(t)[:700]
            assert t.get("model","")==expect and t.get("effort","")==effort,(key,expect,t.get("model"),t.get("effort"),t.get("trace"))
            if fast is not None:assert t.get("fast",False)==fast,t.get("trace")
            return t
        with MODELS["server"](bin,folder,cli) as addr,V3["client"](addr) as call:
            call("create","saved",source="...\n\n#:intro PrivateMarker\n\n$n$\n")
            saved=policy(addr)
            listing=settings(addr,"model_catalog",op="model_catalog")["options"]
            assert listing[0]["ultrafast"] and "persistent" in listing[1]["efforts"]
            assert not listing[1].get("ultrafast")
            ask("ありがとう","gpt-6-luna","low",True)
            ask("記事を書いて","gpt-6.10-sol","high",True)
            ask("読みやすくして","gpt-6.3-astra","xhigh",True,app="book")
            ask("画面を見て","gpt-6.1-terra","high")
            ask("/ai active")
            assert ask("直して","gpt-6.3-astra","xhigh")["trace"]["improve"] == "active"
            assert ask("続けてください","gpt-6.3-astra","xhigh")["trace"]["improve"] == "active"
            ask("/ai off")
            assert ask("続けておいて","gpt-6.10-sol","high")["trace"]["improve"] == "off"
            ask("/ai default")
            ask("1000件を抽出","gpt-6-luna","high",False)
            ask("/ai pin 重要な方針")
            ask("反例は？","gpt-6.3-astra","max",True)
            ask("続けて","gpt-6.3-astra","max",True)
            ask("続けてください.","gpt-6.3-astra","max",True)
            ask("/fast off")
            ask("この仮定、外せる？","gpt-6.3-astra","xhigh",False)
            ask("/fast auto")
            ask("/ai once astra")
            ask("相談","gpt-6.3-astra","medium")
            ask("相談","gpt-6.10-sol","medium")
            ask("/ai bad")
            ask("相談","gpt-6.10-sol","medium")
            ask("/ai bad")
            ask("相談","gpt-6.3-astra","xhigh")
            ask("/ai reset")
            ask("確認用","gpt-6.10-sol","medium")
            assert "要修正 2" in ask("/ai stats")["reply"]
            ask("急ぎの相談","gpt-6.10-sol","medium",True)
            assert (folder/"log").read_text().splitlines()[-1].endswith(" fast")
            policy(addr,ultrafast=True)
            ask("急ぎの相談","gpt-6.10-sol","medium",True)
            assert (folder/"log").read_text().splitlines()[-1].endswith(" ultrafast")
            ask("反例は？","gpt-6.1-sol","low",False,agents={"model":"gpt-6.1-sol","effort":"low"})
            t=ask("第3章を全面改訂","gpt-6.3-astra","xhigh",app="book",permission="accept_edits")
            assert "独立照合 2回" in str(t["trace"]),t
            assert [s.split()[0] for s in (folder/"log").read_text().splitlines()[-5:]]==["worker","act","inspect","revise","inspect"]
            old=json.loads((folder/"catalog").read_text())
            (folder/"catalog").write_text(json.dumps(old+[row("gpt-7-sol")]))
            settings(addr,"model_catalog",op="model_catalog")
            ask("記事を書いて","gpt-7-sol","high")
            settings(addr,"conflict",op="set_model_preferences",base=saved["revision"],models=saved["models"])
        (folder/"quota").write_text("94")
        with MODELS["server"](bin,folder,cli) as addr,V3["client"](addr) as call:
            assert settings(addr,op="model_preferences")["routing"]["ultrafast"]
            ask("反例は？","gpt-6.3-astra","max",False)
            ask("/fast on")
            ask("反例は？","gpt-6.3-astra","max",True)
            ask("/fast auto")
            policy(addr,family="fixed")
            ask("ありがとう","gpt-6.3-astra","xhigh")
        print(f"PASS · {counter} requests, metadata refresh, reviewer, isolation, quota, restart, feedback and fixed model")
if __name__=="__main__":main(Path(sys.argv[1]).resolve(strict=True))
