chat-approve-edits-automatically = Accept edits
chat-permission-auto = Auto
chat-permission-allow-all = Allow all
chat-ask-every-time = Ask
chat-auto-approved-count = { $count } automatically allowed
chat-plan-only = Plan only
chat-send = Send
chat-stop-reply = Stop reply
chat-tool-calls = { $calls ->
    [one] { $calls } tool call
   *[other] { $calls } tool calls
    }
chat-copy-message = Copy message
chat-copy-code = Copy
chat-status-count = { $count } { $count ->
    [one] job
   *[other] jobs
    }
chat-status-workers = { $count } { $count ->
    [one] worker
   *[other] workers
    }
chat-goal-verification = Done{ STATUS_SEPARATOR() }please check ({ $reason })
chat-goal-paused = Paused

## Composer commands

chat-write-a-message = Write a message
chat-sending = Sending
chat-answer = Answer
chat-get-result = Get result
chat-create-thread-prompt = Create a thread to start chatting.
chat-approve = Approve
chat-decline = Decline
chat-answering-worker = Answering worker
chat-back-to-chat = Back to chat
