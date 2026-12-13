"""Optional offline comparisons. Use synthetic inputs only, no agent or external API."""
import argparse
import hashlib
import json
from pathlib import Path
import re

SOURCE = Path(__file__).resolve().parents[1] / "src"


def compact(obj):
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def counts(log):
    import tiktoken
    encode = tiktoken.get_encoding("o200k_base").encode_ordinary
    found = set()
    for line in log.read_text().splitlines():
        if not line.startswith("prompt_sample "):
            continue
        row = json.loads(line.split(" ", 1)[1])
        found.add(row["case"])
        for mode in ("old", "new"):
            total = sum(len(encode(row["system"])) + len(encode(text)) for text in row[mode])
            print(compact(dict(case=row["case"], mode=mode, calls=len(row[mode]), tokens=total)))
    if found != {"desk_rows", "activity"}:
        raise ValueError("Run both Rust fixture tests with FUZUKUE_PROMPT_SAMPLES=1 and --nocapture")


def infer(model, instruction, data, limit):
    prompt = ("<|im_start|>system\n" + instruction + "<|im_end|>\n<|im_start|>user\n" +
              data + "<|im_end|>\n<|im_start|>assistant\n")
    model.reset()
    result = model.create_completion(prompt, temperature=0, max_tokens=limit,
                                     stop=["<|im_end|>"], seed=866)
    before, end, reply = result["choices"][0]["text"].partition("</think>")
    usage = result["usage"]
    # Record lengths only. Missing delimiters are incomplete trials.
    n = len(model.tokenize(before.encode(), add_bos=False, special=True)) if end else None
    return dict(input=usage["prompt_tokens"], generated=usage["completion_tokens"], thinking=n), reply


def modes(i):
    return ("old", "new") if i % 2 == 0 else ("new", "old")


def edits(model):
    source = (SOURCE / "jobs/document_edits.rs").read_text()
    old = re.search(r'const INSTRUCTIONS: &str = "(.*?)";', source)[1]
    new = re.search(r'const SELECTION_INSTRUCTIONS: &str = r#"(.*?)"#;', source, re.S)[1]
    prefix = ("Instrument settings and calibration.\n"
              "Measure three points before use. All measurements use the same reference standard.\n"
              "The previous run is archived, and only the new run is described below.\n") * 3
    suffix = ("\nThe readings are stored in the local archive.\n"
              "Use a new worksheet for each run. Leave the original worksheet intact.\n") * 3
    document = dict(id="document-0001", display_name="example.txt", parent=None,
                    locator=dict(toryo_id="fixture", root_id="demo", relative_path="example.txt"))
    cases = [
        ("Replace the selected number with 15.", prefix+"Sample count: ", "12", suffix, "15"),
        ("選択した語を「水温」に置き換える。", prefix+"測定対象は", "室温", "。"+suffix, "水温"),
        ("Replace the selected ID with F9.", prefix+"Station ID: ", "C7", suffix, "F9"),
        ("選択範囲を正確に「17:00」に変更。", prefix+"測定時刻は", "16:00", "から。"+suffix, "17:00"),
        # Additional cases run after choosing the instruction order.
        ("選択した地名を「青森」に変更。", prefix+"場所は", "秋田", "。"+suffix, "青森"),
        ("Change only the selected speed to 75 km/h.", prefix+"Speed: ", "70 km/h", suffix, "75 km/h"),
        ("選択した変数だけを beta に置き換えて。", prefix+"let ", "alpha", " = 2;"+suffix, "beta"),
        ("Delete the selected sentence and leave the rest untouched.",
         prefix, "This sentence is obsolete.", suffix, ""),
    ]
    for i, (instruction, left, selection, right, target) in enumerate(cases):
        for mode in modes(i):
            text = left + selection + right
            if mode == "old":
                data = dict(document=document, history=[], instruction=instruction, selected_text=selection)
                data["edit"] = dict(base=dict(text=text, revision=hashlib.sha256(text.encode()).hexdigest()),
                                    selection=dict(start=len(left.encode()), end=len((left+selection).encode())))
                payload = compact(data)
            else:
                data = dict(document=json.loads(compact(document)), history=[], before_selection=left,
                            selected_text=selection, suffix=right, instruction=instruction)
                payload = json.dumps(data, ensure_ascii=False, separators=(",", ":"))
            usage, result = infer(model, old if mode == "old" else new, payload, 1100)
            valid = exact = False
            try:
                answer = json.loads(result)
                full = answer.get("text")
                if mode == "new" and full is None:
                    full = left + answer["replacement"] + right
                valid = (isinstance(full, str) and isinstance(answer["summary"], str)
                         and bool(answer["summary"].strip())
                         and not ("text" in answer and "replacement" in answer))
                exact = valid and full == left + target + right
            except (ValueError, KeyError, TypeError, AttributeError):
                pass
            print(compact(dict(task="edit", case=i, mode=mode, valid=valid, exact=exact, **usage)), flush=True)


def progress(model):
    source = (SOURCE / "running_work.rs").read_text()
    dev = re.search(r'const MODEL_INSTRUCTIONS: &str = "(.*?)";', source)[1]
    cases = [
        ("cargo test", "test limit ... FAILED\nerror: assertion failed in limit\n", 1),
        ("cargo build", "Finished release build successfully.\n", 0),
        ("pytest", "E   ValueError: invalid color\n1 failed, 12 passed\n", 1),
        ("python3 -m unittest", "Ran 42 tests in 1.0s\nOK\n", 0),
    ]

    def record(method, **fields):
        return dict(method="item/" + method, details=dict(threadId="thread-1", turnId="turn-2", **fields))

    for i, (command, output, code) in enumerate(cases):
        for mode in modes(i):
            item = dict(command=command, type="commandExecution", id="c1")
            records = [record("started", item=item)]
            data = "".join(f"building module_{j}\n" for j in range(20)) + output
            for line in ([data] if mode == "new" else data.splitlines(keepends=True)):
                records.append(record("commandExecution/outputDelta", itemId="c1", delta=line))
            records.append(record("completed", item=dict(**item, exitCode=code)))
            prompt = dict(language="en", state="Running", current_context=dict(questions=[], active_commands=[]),
                          older_claude_shell_history=False, previous_batch_summary=None, activity=records)
            usage, reply = infer(model, dev, compact(prompt), 1200)
            print(compact(dict(task="progress", case=i, mode=mode, summary=reply.strip(), **usage)), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--samples", type=Path, help="Rust test output with synthetic prompt samples")
    parser.add_argument("--model", type=Path, help="Local Qwen3-0.6B Q8_0 GGUF for paired generation")
    args = parser.parse_args()
    if not args.model and not args.samples:
        parser.error("Specify --samples or --model")
    if args.samples:
        counts(args.samples)
    if args.model:
        from llama_cpp import Llama
        llm = Llama(model_path=str(args.model), n_ctx=4096, n_threads=6, n_threads_batch=6,
                    verbose=False, seed=866)
        edits(llm)
        progress(llm)
