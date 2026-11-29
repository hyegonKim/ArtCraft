# Working on ArtCraft

These rules apply to every coding agent (Claude, Codex, Antigravity/Gemini) and to people.

## One working copy

- The only working copy is `C:\ct\artcraft` (migrated 2026-11-28/29 after the external `E:` HDD failed with `0x800701B1` / `os error 433`). Write code here and nowhere else.
- Do not edit, build in, or copy files from any retired checkout: `E:\Projects\AI_BibeCoding\ArtCraft`,
  `C:\Projects\AI_BibeCoding\ArtCraft`, `*_C_residual\ArtCraft`, `ArtCraft-hevc-validation`,
  `ArtCraft-portable-fixtures-pr`, `artcraft-github-integration-*`. They are retired.
- Never copy files from one checkout into another. Copying carries edits but not deletions, which is
  how 1,510 deleted files came back and broke the soundcraft and lightcraft builds (2026-11-26).
- Do not create extra clones or `git worktree`s. Use a branch in this checkout instead.

## Git

- GitHub (`hyegonKim/ArtCraft`) is the source of truth; `main` is the integration branch.
- Start work with `git pull` on `main`, then create a branch such as `claude/<topic>`,
  `codex/<topic>` or `agy/<topic>` so it is clear which agent owns it.
- Commit small and push the branch the same day.
- Merge into `main`, push `main` to `origin`, then delete the topic branch cleanly.
- Before staging, check for zero-filled or unreadable files; the disk has produced both.

## Builds

- Each app folder (`filmcraft/`, `photocraft/`, …) is its own Cargo workspace; run cargo inside it.
- If a build fails with `os error 1392` (file corrupted), delete that workspace's `target/` and rebuild,
  or set `CARGO_TARGET_DIR` to a folder on C:.
