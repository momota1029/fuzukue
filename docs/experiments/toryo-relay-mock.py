import http.server, http.client, json, os, subprocess, tempfile, threading, pathlib, sys

CODEX, CLAUDE = sys.argv[1:3]
AUTH_MODE = sys.argv[3] if len(sys.argv) > 3 else "token"
if AUTH_MODE not in ("token", "api-key"):
    raise SystemExit("auth mode must be token or api-key")
state={"mode":"", "calls":0}
def event(kind, data):
    return ("event: "+kind+"\ndata: "+json.dumps(data,separators=(",",":"))+"\n\n").encode()
class Upstream(http.server.BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_POST(self):
        body=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        tools=body.get("tools",[])
        names=[t.get("name",t.get("function",{}).get("name")) for t in tools]
        print("UPSTREAM",json.dumps({"path":self.path,"auth":self.headers.get("Authorization"),"x_api_key":self.headers.get("x-api-key"),"stream":body.get("stream"),"tools":names ,"tool_result_seen":("RELAY_TOOL_OK" in str(body.get("input",body.get("messages",[]))))}),flush=True)
        state["calls"]+=1
        toolmode=state["mode"].endswith("tool") and state["calls"]==1
        if "responses" in self.path:
            if toolmode:
                name=next((n for n in names if n in ("shell_command","shell","exec_command")),None)
                args={"cmd":"echo RELAY_TOOL_OK"} if name=="exec_command" else ({"command":"echo RELAY_TOOL_OK"} if name!="shell" else {"command":["echo","RELAY_TOOL_OK"]})
                item={"type":"function_call","id":"fc_1","call_id":"call_1","name":name,"arguments":json.dumps(args),"status":"completed"}
                chunks=[event("response.output_item.done",{"type":"response.output_item.done","output_index":0,"item":item}),event("response.completed",{"type":"response.completed","response":{"id":"resp_1","object":"response","status":"completed","output":[item],"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}})]
            else:
                item={"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[{"type":"output_text","text":"RELAY_STREAM_OK","annotations":[]}]}
                chunks=[event("response.output_item.added",{"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg_1","role":"assistant","status":"in_progress","content":[]}}),event("response.output_text.delta",{"type":"response.output_text.delta","delta":"RELAY_STREAM_OK","item_id":"msg_1","output_index":0,"content_index":0}),event("response.output_item.done",{"type":"response.output_item.done","output_index":0,"item":item}),event("response.completed",{"type":"response.completed","response":{"id":"resp_1","object":"response","status":"completed","output":[item],"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}})]
        else:
            base={"id":"msg_mock","type":"message","role":"assistant","model":"mock","content":[],"stop_reason":None,"stop_sequence":None,"usage":{"input_tokens":1,"output_tokens":1}}
            chunks=[event("message_start",{"type":"message_start","message":base})]
            if toolmode:
                name=next((n for n in names if n.lower()=="bash"),None)
                chunks += [event("content_block_start",{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_mock","name":name,"input":{}}}),event("content_block_delta",{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":json.dumps({"command":"echo RELAY_TOOL_OK"})}}),event("content_block_stop",{"type":"content_block_stop","index":0}),event("message_delta",{"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":None},"usage":{"output_tokens":1}})]
            else:
                chunks += [event("content_block_start",{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),event("content_block_delta",{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"RELAY_STREAM_OK"}}),event("content_block_stop",{"type":"content_block_stop","index":0}),event("message_delta",{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":None},"usage":{"output_tokens":1}})]
            chunks += [event("message_stop",{"type":"message_stop"})]
        data=b"".join(chunks)
        self.send_response(200); self.send_header("Content-Type","text/event-stream"); self.send_header("Content-Length",str(len(data))); self.end_headers()
        for chunk in chunks:
            self.wfile.write(chunk); self.wfile.flush()
class Relay(http.server.BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_POST(self):
        data=self.rfile.read(int(self.headers["Content-Length"]))
        print("RELAY",json.dumps({"path":self.path,"auth":self.headers.get("Authorization"),"x_api_key":self.headers.get("x-api-key")}),flush=True)
        headers={k:v for k,v in self.headers.items() if k.lower() not in ("authorization","x-api-key","host","content-length","connection")}
        headers["Authorization"]="Bearer dummy-upstream"
        con=http.client.HTTPConnection("127.0.0.1",up.server_port,timeout=10)
        con.request("POST",self.path,data,headers); res=con.getresponse()
        self.send_response(res.status)
        for k,v in res.getheaders():
            if k.lower() in ("content-type","content-length"): self.send_header(k,v)
        self.end_headers()
        while True:
            buf=res.read(256)
            if not buf: break
            self.wfile.write(buf); self.wfile.flush()
        con.close()
up=http.server.ThreadingHTTPServer(("127.0.0.1",0),Upstream)
relay=http.server.ThreadingHTTPServer(("127.0.0.1",0),Relay)
for server in (up,relay): threading.Thread(target=server.serve_forever,daemon=True).start()
root=tempfile.mkdtemp(prefix="relay-trial-",dir=os.environ["TMPDIR"])
home=pathlib.Path(root)
env={"PATH":"/usr/bin:/bin","HOME":root,"XDG_CONFIG_HOME":root+"/config","XDG_CACHE_HOME":root+"/cache","XDG_DATA_HOME":root+"/data","XDG_STATE_HOME":root+"/state","CODEX_HOME":root+"/codex","CLAUDE_CONFIG_DIR":root+"/claude","TMPDIR":root,"LANG":"C.UTF-8","TERM":"dumb","NO_COLOR":"1","DISABLE_TELEMETRY":"1","DISABLE_ERROR_REPORTING":"1","DISABLE_NON_ESSENTIAL_MODEL_CALLS":"1","CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC":"1","ANTHROPIC_BASE_URL":"http://127.0.0.1:"+str(relay.server_port),"ANTHROPIC_AUTH_TOKEN":"dummy-client","RELAY_KEY":"dummy-client"}
if AUTH_MODE == "api-key":
    del env["ANTHROPIC_AUTH_TOKEN"]
    env["ANTHROPIC_API_KEY"] = "dummy-client"
home.joinpath("codex").mkdir()
home.joinpath("codex/config.toml").write_text('model_provider = "relay"\nmodel = "gpt-5"\n[model_providers.relay]\nname = "relay"\nbase_url = "http://127.0.0.1:'+str(relay.server_port)+'/v1"\nenv_key = "RELAY_KEY"\nwire_api = "responses"\nsupports_websockets = false\n')
for label,exe in (("codex",CODEX),("claude",CLAUDE)):
    v=subprocess.run([exe,"--version"],env=env,cwd=root,text=True,capture_output=True,timeout=10)
    print("VERSION",label,v.returncode,v.stdout.strip(),v.stderr.strip(),flush=True)
    for mode in ("text","tool"):
        state.update(mode=label+"-"+mode,calls=0)
        if label=="codex":
            args=[exe,"exec","--skip-git-repo-check","--sandbox","danger-full-access","Reply briefly."]
        else:
            args=[exe,"-p","--model","claude-sonnet-4-5","--allowedTools","Bash","--tools","Bash","--","Reply briefly."]
        print("RUN",label,mode,flush=True)
        try:
            p=subprocess.run(args,env=env,cwd=root,text=True,capture_output=True,timeout=35)
            print("RESULT",label,mode,"exit",p.returncode,"OUT",p.stdout[-2500:],"ERR",p.stderr[-2500:],flush=True)
        except subprocess.TimeoutExpired as e:
            print("TIMEOUT",label,mode,"OUT",e.stdout,"ERR",e.stderr,flush=True)
