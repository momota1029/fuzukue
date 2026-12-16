# Recording verified work from outside Fuzukue Dev

Use this optional Unix maintenance command when work tracked by a conversation has already been delivered outside its worker jobs. The normal app and server builds omit the tool. It has no network endpoint.

Close Dev normally, back up the conversation database using the SQLite backup API and prepare a private JSON file with the conversation ID and the exact original titles and specifications. Include specific evidence for each completed item. Exclude uncertain items and anything waiting for a human decision.

```json
{
  "thread_id": "synthetic",
  "items": [
    {"id": 1, "text": "Check the example", "spec": "Open and reload", "evidence": "The isolated reload test passed on build abc123."}
  ]
}
```

```sh
cargo build --locked -p fuzukue-server --features dev-todo-complete --bin dev-todo-complete
db="$HOME/.fuzukue-dev/server/conversations.sqlite3"
target/debug/dev-todo-complete --dry-run "$db" < batch.json
target/debug/dev-todo-complete --apply "$db" < batch.json
```

Use the same input for both commands. The second command rechecks every item in one exclusive transaction. The tool requires the profile and server leases, no Mac run marker, a current database schema, no active work, and open items with matching text and specifications. A single stale or duplicate entry aborts the batch. Completion updates the normal evidence and worker-link state. No items are deleted. Reopen Dev and check the recorded evidence. Keep the input file out of source control and external reports.
