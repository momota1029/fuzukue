# Thread permission modes

The client presents the five choices from the original Workbench. The server stores an explicit choice per thread and captures it at desk-turn admission. New threads start in Confirm. User, scheduled, external, and worker-event turns use the same selection. A delegated job keeps the mode of its originating turn. Change the selection between desk turns. The selector is part of the desktop protocol and has no agent tool.

Confirm uses a read-only Codex desk with native approvals and Claude Code's manual mode. Edit only uses Codex workspace writes and Claude Code's acceptEdits. Plan only uses native planning, read-only MCP access, and read-only project jobs. Auto uses Claude Code's Auto mode. Codex keeps the original workspace-write and on-request settings. The original Workbench's additional automatic review is specific to that stack. Allow all applies the native host-access modes and resolves approval prompts through the server. The transcript records each approval the server resolves automatically. Questions still use the answer path.

Toryo's registered workspace controls continue to apply. A mode can narrow a worker to read-only or planning and select native approval handling within those controls. Toryo does not provide the original Workbench's host-access profile or Claude Code's full permission selector. A read-only Toryo grant keeps its escalation disabled. Allow all automatically answers Toryo approvals available under the configured route.

Git Watch shows the same proposed push range before seeking consent. Codex uses its native MCP elicitation. For Claude Code, the configured Git Watch process sends the request through the existing scoped desk MCP connection. Both reach the same server decision and audit path.
