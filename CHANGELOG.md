# Changelog

Changes awaiting release follow the [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

## [Unreleased]

### Fixed

#### 2026-12-07

- Bound the format readers by the real input: hostile counts declared by a `.mdl` file and compressed-texture block dimensions can no longer drive gigabyte reservations (`wallora-formats`), and a declared LZ4 size is refused past a ratio the format cannot reach.
- Keep a UTF-8 character split across two steamcmd reads whole instead of decoding it as two replacement characters (`wallora-library`).
- Refuse uniform blocks over 64 KiB before anything is created: a Workshop shader's constant array compiled to a span driving a gigabyte allocation on every drawn frame (`wallora-render`).
- Reject an empty Workshop identifier as a collection title, and an empty `ok`/`fail` identifier as a change result (`wallora-library`).
- Fail cleanly on a texture whose first image has no first mip instead of panicking in the inspector (`wallora-formats`, `wallora-inspect`).
