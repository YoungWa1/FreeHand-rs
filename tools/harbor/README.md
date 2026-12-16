# Harbor with the Rust runtime

Harbor loads an agent through a Python plugin (`harbor run -a module:Class`), so the **host** entry cannot be a pure
Rust type. The container-side runtime can be Rust: Harbor uploads a session directory and runs `src/run.sh`, and that
script can exec the Rust `freehand` binary with `--harbor-root`.

## Why a Python shim is still required

`FreehandAgent` subclasses `harbor.agents.base.BaseAgent` and is instantiated by Harbor's Python process. There is no
subprocess/HTTP agent protocol in Harbor that a Rust binary could implement instead. Keeping a thin Python adapter is
therefore the only way to be loaded by `harbor run`; all model/turn/transcript/tool work stays in Rust.

## Container layout

Upload into the Harbor session root (`$FREEHAND_SESSION`, normally `/freehand`):

```
freehand/                 # Rust binary for the task image (linux/musl or the distro's glibc)
src/freehand              # same binary, executable
src/run.sh                # tools/harbor/run.sh
prompt.md
config.json
task.md
```

`run.sh` does:

```sh
exec "$H/src/freehand" -p "$(cat "$H/task.md")" --harbor-root "$H" 2>>"$H/log/stderr.log"
```

`--harbor-root` is a hidden CLI extension: it opens the existing directory as the session, reading `config.json` and
`prompt.md` in place, and writes `transcript.json`, `log/` and `.state/meta.json` there. Harbor's existing metadata
poller then reads `input_tokens` / `cached_tokens` / `output_tokens` / `cost_usd` exactly as before.

## Host shim

Keep the upstream `FreehandAgent` class for `setup`/`run`/`_poll_meta`/`download_dir`, but replace the uploaded tree:
upload the Rust binary and `run.sh` above instead of `runtime/src/agent.py`. The shim never needs Python inside the task
image; Harbor itself still needs its Python package on the host.

This is the equivalent implementation the Rust port can provide without depending on a Harbor API change.
