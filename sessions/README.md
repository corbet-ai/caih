# sessions

`chat-export <session.jsonl> <out.md> [title]` writes the readable part of a Claude
Code session transcript: the user's messages and the text replies, without tool
calls, outputs or system context. Read the result before sharing it: it holds
whatever was typed. `CHAT_EXPORT_SPEAKER` and `CHAT_EXPORT_NOTE` set the user's
name in the record and a line under its head.
