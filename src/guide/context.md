# Keeping context small
- Call `overview` first; do not call every tool "just in case".
- Pass `section` and `query` instead of reading whole lists.
- Default `limit` is enough; page with `offset` only when needed.
- Each answer is capped at about 4 KB and says when lines were cut.
- Do not repeat a call within 15 seconds, the answer will be the same.
- Summarize tool output for the user instead of pasting it back.
