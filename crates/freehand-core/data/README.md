# `model-metadata.json`

Offline model capability + reasoning-effort snapshot, copied unchanged from upstream FreeHand
`src/freehand/model-metadata.json` (`__version__ = "0.1.3"`, commit `7b0523e`).

- 1 387 897 bytes, SHA-256 `02e561086ec153e52418205bd05ddfa25b7774a8c009475abad6058eb8afa868`
- source URL recorded inside the file: `https://models.dev/api.json` (the `sha256` field is the hash of that upstream
  payload, not of this file)
- 5142 models, 303 effort services

`freehand_core::modelmetadata` reads the first readable candidate of `$FREEHAND_MODEL_METADATA`, next to the
executable, this directory, the sidecar build, then the upstream checkout (see `candidate_paths`). The bytes are also
compiled in with `include_str!` as a last resort so a packaged binary keeps correct effort levels even when the
sidecar data file was not copied.

Refresh (only when porting a newer upstream snapshot):

1. copy `E:/Agent/FreeHand/src/freehand/model-metadata.json` over this file;
2. regenerate the parity fixture:
   `E:/Agent/.py-embed/python.exe crates/freehand-core/tests/gen_modelmetadata_expected.py`;
3. `cargo test -p freehand-core` — `the_vendored_snapshot_is_the_exact_file_the_fixture_was_generated_from` fails until
   the fixture (and therefore the SHA-256/byte-count pins) is regenerated.
