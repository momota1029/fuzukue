Use **Chat → + → Development** to work in the current conversation.

1. Choose the repository in **Work folders**. This is separate from the **Project** folder for documents.
2. Check permissions above the prompt. Use **Plan only** for investigation, or **Auto** to edit and run commands inside the workspace. A shared server also needs development access.
3. Include reproduction steps, expected behavior and tests. Review the Git diff in **Work folders** after the change. The diff also includes pre-existing work.

Codex without a responder can work directly in the selected folder. When using a responder, Claude or OpenRouter, select one clean Git repository with at least one commit and configure Git workers to make changes. Claude and OpenRouter workers can edit files but cannot run shell commands or tests.

Try `/help yulang` for a language example or `/help yu-dev` for development steps.
