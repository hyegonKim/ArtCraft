# Working on ArtCraft

These rules apply to every coding agent (Claude, Codex, Antigravity/Gemini) and to people.

## One Single Shared Working Copy (`C:\ct\artcraft`)

- The **only** working copy for all of ArtCraft (including `filmcraft/`) is **`C:\ct\artcraft`**, backed by `https://github.com/hyegonKim/ArtCraft` (`main`, with `filmcraft/` at `https://github.com/hyegonKim/ArtCraft/tree/main/filmcraft` automatically mirrored to `https://github.com/hyegonKim/filmcraft` via GitHub Actions).
- Do **not** edit, build in, or commit from `E:\Projects\AI_BibeCoding\ArtCraft` or `C:\Projects\AI_BibeCoding\ArtCraft`. Both are retired anchors (`E:` has hardware bad sectors `0xC000009C`, and all Codex FilmCraft work from `E:` has been merged into `C:\ct\artcraft\filmcraft` and pushed to `https://github.com/hyegonKim/ArtCraft`).
- Always `cd C:\ct\artcraft`, `git pull --ff-only origin main`, work on a topic branch (`codex/<topic>` or `agy/<topic>`), merge into `main`, and push `origin main` so Codex and Antigravity never diverge or conflict.
