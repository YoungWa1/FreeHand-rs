"""Regenerate `tests/fixtures/modelmetadata_expected.json` from the upstream Python module.

    E:/Agent/.py-embed/python.exe crates/freehand-core/tests/gen_modelmetadata_expected.py

The Rust port must agree with *these* values, not with values typed by hand. The generator imports
`E:/Agent/FreeHand/src/freehand/modelmetadata.py` (upstream FreeHand @ 7b0523e, `__version__ = 0.1.3`) directly
by path, so importing the package `freehand/__init__.py` (and its dependencies) is not needed. `modelmetadata.py`
itself only uses the standard library.

`model-metadata.json` comes from upstream `src/freehand/model-metadata.json`; the copy in
`crates/freehand-core/data/model-metadata.json` must stay byte-identical (the Rust tests check the SHA-256 in
`source` below). Nothing here touches a network service.
"""
from __future__ import annotations

import hashlib
import importlib.util
import json
import sys
import urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]                      # E:/Agent/freehand-rs
UPSTREAM = Path(r"E:/Agent/FreeHand/src/freehand")
SNAPSHOT = ROOT / "crates/freehand-core/data/model-metadata.json"
OUTPUT = HERE / "fixtures/modelmetadata_expected.json"


def load_upstream():
    path = UPSTREAM / "modelmetadata.py"
    spec = importlib.util.spec_from_file_location("upstream_modelmetadata", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def catalog_entry(context=96000, output=12000, **extra):
    return {"limit": {"context": context, "output": output}, "modalities": {"input": ["text", "image"]},
            "reasoning": True, **extra}


def main() -> int:
    m = load_upstream()
    data = json.loads(SNAPSHOT.read_text(encoding="utf-8"))
    bundled = m.bundled()

    def effort(*values):
        return {"type": "effort", "values": list(values)}

    # ---- clean / capabilities -------------------------------------------------------------------------------------
    clean_inputs = [
        {},
        {"context_window": 200000, "max_output_tokens": 32000, "reasoning": True,
         "input_modalities": ["image", "text"]},
        {"context_window": 0, "max_output_tokens": -1, "reasoning": False},
        {"context_window": True, "max_output_tokens": False},
        {"context_window": 1.5, "max_output_tokens": "1"},
        {"context_window": 100_000_000, "max_output_tokens": 100_000_001},
        {"context_window": None, "max_output_tokens": 0},
        {"context_window": 123, "api_key": "not-metadata", "pricing": {"input": 42}},
        {"input_modalities": ["text", "image", "text"]},
        {"input_modalities": ["text", ""]},
        {"input_modalities": []},
        {"input_modalities": "text"},
        {"input_modalities": [1, "text"]},
        {"reasoning": "true", "max_output_tokens": 5},
        {"reasoning": 1, "max_output_tokens": 5},
        [1, 2],
        None,
        "unknown",
        True,
        0,
    ]
    capabilities_inputs = [
        catalog_entry(),
        {"limit": {"context": 1000}, "modalities": {"input": ["text"]}},
        {"limit": {"context": 1000, "output": 100}},
        {"limit": [], "modalities": [], "reasoning": "true"},
        {"limit": {"context": True, "output": 10}, "modalities": {"input": ["text", ""]}, "reasoning": False},
        {},
        {"limit": {"context": 100_000_001, "output": 7}, "reasoning": True},
    ]

    # ---- build ----------------------------------------------------------------------------------------------------
    build_catalogs = {
        "upstream_conflicts": {
            "a": {"models": {"same": catalog_entry(96000, 12000),
                             "maker/same": catalog_entry(64000, 8000),
                             "maker/other": catalog_entry(72000, 9000)}},
            "b": {"models": {"same": catalog_entry(48000, 16000, reasoning=False,
                                                   modalities={"input": ["text"]})}},
        },
        "malformed_fields": {
            "broken": None,
            "no-models": {"models": []},
            "p": {"models": {
                "invalid": "bad",
                "empty": {"limit": [], "modalities": [], "reasoning": "true"},
                "good": catalog_entry(api_key="not-metadata", pricing={"input": 42}),
            }},
        },
        "aliases_only_when_not_shadowed": {
            "p": {"models": {
                "vendor/alpha": catalog_entry(10, 20),
                "alpha": catalog_entry(30, 40),
                "vendor/beta": catalog_entry(50, 60),
                "vendor/nested/gamma": catalog_entry(70, 80),
                "": catalog_entry(90, 100),
            }},
        },
        "modality_intersection_and_reasoning_all": {
            "a": {"models": {"m": catalog_entry(100, 10, modalities={"input": ["text", "image"]})}},
            "b": {"models": {"m": catalog_entry(90, 20, modalities={"input": ["image", "text", "pdf"]},
                                                reasoning=False)}},
            "c": {"models": {"m": catalog_entry(80, 30, reasoning=True)}},
        },
        "empty": {},
    }
    build = {name: {"catalog": catalog, "expected": m.build(catalog)} for name, catalog in build_catalogs.items()}
    reversed_catalog = dict(reversed(list(build_catalogs["upstream_conflicts"].items())))
    build["order_independent"] = {"catalog": build_catalogs["upstream_conflicts"],
                                  "expected": m.build(reversed_catalog)}

    # `build` and `build_efforts` over ids taken from the real snapshot: aliasing, min and modality intersection on
    # realistic names (`@cf/vendor/model`, `vendor/model`), plus a second provider publishing the same ids.
    slash_models = sorted(name for name in bundled if "/" in name)[:120]

    def catalog_info(name):
        info = bundled[name]
        return {"limit": {"context": info.get("context_window"), "output": info.get("max_output_tokens")},
                "modalities": {"input": info.get("input_modalities")},
                "reasoning": info.get("reasoning")}

    realistic = {
        "alpha": {"models": {name: catalog_info(name) for name in slash_models}},
        "beta": {"models": {name: {"limit": {"context": (bundled[name].get("context_window") or 1000) // 2,
                                            "output": 999},
                                  "modalities": {"input": ["text"]}, "reasoning": False}
                            for name in slash_models[:60]}},
    }
    build["realistic_snapshot_models"] = {"catalog": realistic, "expected": m.build(realistic)}

    # ---- effort_levels --------------------------------------------------------------------------------------------
    effort_level_cases = [
        [{"type": "effort", "values": ["low", "high", "max"]}],
        [{"type": "toggle"}],
        [{"type": "toggle"}, {"type": "effort", "values": ["max", "minimal", "high"]}],
        [{"type": "effort", "values": ["max", "none", "low"]}],
        [{"type": "effort", "values": ["none"]}],
        [{"type": "toggle"}, {"type": "effort", "values": ["none"]}],
        [{"type": "toggle"}, {"type": "effort", "values": ["medium"]}],
        [],
        [{"type": "budget_tokens", "min": 1024}],
        {"type": "toggle"},
        "toggle",
        [{"type": "effort", "values": "low"}],
        [{"type": "effort", "values": [1, "low", None]}],
        [None, 3, "x", {"type": "effort", "values": []}],
        [{"type": "toggle"}, {}],
    ]
    effort_levels = [{"options": case, "expected": m.effort_levels(case)} for case in effort_level_cases]

    # ---- clean_efforts --------------------------------------------------------------------------------------------
    clean_efforts_cases = [
        None,
        {},
        {"h": {"m": "low max", "bad": "loud", "n": 3}, "x": []},
        {"h": {"m": "", "n": "  "}},
        {"h": {"m": "low  low\t high"}},
        {"h": {"m": "low\x1chigh"}},
        {"h": {"m": ["low"]}},
        {"h": None},
        "not-a-table",
    ]
    clean_efforts = [{"value": case, "expected": m.clean_efforts(case)} for case in clean_efforts_cases]

    # ---- build_efforts --------------------------------------------------------------------------------------------
    build_efforts_catalogs = {
        "upstream_services": {
            "moonshotai": {"api": "https://api.moonshot.ai/v1", "models": {
                "kimi-k3": {"reasoning_options": [effort("low", "high", "max")]}}},
            "resale": {"api": "https://resale.example/v1", "models": {
                "kimi-k3": {"reasoning_options": [{"type": "toggle"}]}}},
            "anthropic": {"models": {"claude-x": {"reasoning_options": [effort("low", "max")]}}},
            "google-vertex": {"models": {"claude-x@default": {"reasoning_options": []}}},
            "twins-a": {"api": "https://twins.example/a", "models": {
                "m": {"reasoning_options": [effort("low", "high")]}}},
            "twins-b": {"api": "https://twins.example/b", "models": {
                "m": {"reasoning_options": [effort("high", "max")]}}},
            "budget": {"api": "https://budget.example", "models": {
                "m": {"reasoning_options": [{"type": "budget_tokens"}]}}},
            "broken": None,
        },
        "host_normalisation_and_duplicates": {
            "z-upper": {"api": "HTTPS://API.Example.COM/v1", "models": {
                "m": {"reasoning_options": [effort("low", "medium", "high")]}}},
            "a-lower": {"api": "https://api.example.com/v1", "models": {
                "m": {"reasoning_options": [effort("medium", "high", "xhigh")]},
                "n": {"reasoning_options": [effort("high")]}}},
            "middle": {"api": "https://API.example.com", "models": {
                "m": {"reasoning_options": [effort("medium", "xhigh", "max")]}}},
            "no-scheme": {"api": "api.example.org/v1", "models": {
                "m": {"reasoning_options": [effort("low")]}}},
            "http": {"api": "http://api.example.org:8080/v1", "models": {
                "m": {"reasoning_options": [effort("low", "high")]}}},
            "non-string-api": {"api": 42, "models": {"m": {"reasoning_options": [effort("low")]}}},
            "userinfo": {"api": "https://user:pw@api.example.net/v1", "models": {
                "m": {"reasoning_options": [effort("max")]}}},
            "empty-models": {"api": "https://empty.example", "models": {}},
            "models-not-a-dict": {"api": "https://x.example", "models": []},
        },
    }
    build_efforts = {name: {"catalog": catalog, "expected": m.build_efforts(catalog)}
                     for name, catalog in build_efforts_catalogs.items()}

    # ---- efforts --------------------------------------------------------------------------------------------------
    table_a = {"api.moonshot.ai": {"kimi-k3": "low high max", "": "none"},
               "resale.example": {"kimi-k3": "none high"}}
    table_b = {"moonshotai": {"kimi-k3": "none low"}, "api.openai.com": {"gpt": "low medium high"},
               "openai": {"gpt": "low high"}, "gpt": "low medium high xhigh max",
               "gpt@default": "high"}
    table_c = {"services.ai.azure.com": {"a-cs": "low", "a":"max"},
               "azure-cognitive-services": {"a-cs": "medium"},
               "azure": {"a-cs": "high", "a": "low"},
               "aiplatform.googleapis.com": {"v": "low", "v-a": "max"},
               "google-vertex": {"v": "medium", "v-a": "high"},
               "google-vertex-anthropic": {"v": "high", "v-a": "medium"}}
    effort_cases = [
        ([table_a], "https://api.moonshot.ai/v1", "kimi-k3"),
        ([table_a], "https://api.moonshot.ai/v1", "moonshotai/kimi-k3"),
        ([table_a], "https://api.moonshot.ai/v1", "moonshotai/kimi-k3@latest"),
        ([table_a], "https://api.moonshot.ai/v1", "kimi-k3@default"),
        ([table_a], "https://api.moonshot.ai/v1", "vendor/sub/kimi-k3@default"),
        ([table_a], "https://api.moonshot.ai/v1", "kimi-k3@"),
        ([table_a], "https://api.moonshot.ai/v1", "@kimi-k3"),
        ([table_a], "https://API.MOONSHOT.AI/v1", "kimi-k3"),
        ([table_a], "https://resale.example/v1", "kimi-k3"),
        ([table_a], "https://api.anthropic.com", "kimi-k3"),
        ([table_a], "http://127.0.0.1:4000/v1", "kimi-k3"),
        ([table_a], "", "kimi-k3"),
        ([table_a], None, "kimi-k3"),
        ([table_a], "https://api.moonshot.ai/v1", ""),
        ([table_a], "//api.moonshot.ai/v1", "kimi-k3"),
        ([table_a, {"api.moonshot.ai": {"kimi-k3": "max"}}], "https://api.moonshot.ai/v1", "kimi-k3"),
        ([{"other": {"kimi-k3": "max"}}, table_a], "https://api.moonshot.ai/v1", "kimi-k3"),
        ([table_b], "https://api.openai.com/v1", "gpt"),
        ([table_b], "https://chatgpt.com/backend-api", "gpt"),
        ([table_b], "https://foo.api.openai.com/v1", "gpt"),
        ([table_b], "https://notapi.openai.com/v1", "gpt"),
        ([table_b], "https://api.openai.com/v1", "gpt@default"),
        ([table_b], "https://api.openai.com/v1", "openai/gpt"),
        ([table_c], "https://services.ai.azure.com/api", "a-cs"),
        ([table_c], "https://services.ai.azure.com/api", "a"),
        ([table_c], "https://aiplatform.googleapis.com/v1/projects/p/locations/global", "v"),
        ([table_c], "https://aiplatform.googleapis.com/v1/projects/p/locations/global", "v-a"),
        ([table_c], "https://aiplatform.googleapis.com/v1/projects/p/locations/global", "claude-x"),
        ([{"google-vertex-anthropic": {"claude-x": ""}}],
         "https://aiplatform.googleapis.com/v1/projects/p/locations/global", "claude-x"),
        ([{"x": {"m": "low  low"}}], "https://x", "m"),
        ([{"x": {"m": "low\x1chigh"}}], "https://x", "m"),
    ]
    efforts = [{"tables": tables, "api_base": base, "model": model,
                "expected": m.efforts(tables, base, model)}
               for tables, base, model in effort_cases]

    # ---- hostname_of (urllib.parse.urlparse(...).hostname, before `efforts` lower-cases it) ------------------------
    url_cases = [
        "https://api.openai.com/v1", "HTTPS://API.OpenAI.COM/v1", "https://api.moonshot.ai/v1",
        "http://127.0.0.1:4000/v1", "https://user:pw@HOST.Example:8080/x", "https://chatgpt.com/backend-api",
        "https://aiplatform.googleapis.com/v1/projects/p/locations/global",
        "api.anthropic.com", "", None, 0, "localhost:4000/v1", "127.0.0.1:4000/v1",
        "//Foo.Example/x", "///x.y", "https://", "https:///path", "https://[::1]:80/x",
        "https://:80/x", "https://user@/x", "https://x.y@", "https://@x.y", "https://a%2Fb.example/x",
        "https://x.y?q", "https://x.y#f", "file:///etc/hosts", "mailto:a@b", "https://x.y:abc/x",
        "https://x.y:99999999", " https://x.y", "https://x.y ",
    ]
    hostnames = [
        {"api_base": case, "expected": urllib.parse.urlparse(str(case or "")).hostname}
        for case in url_cases
    ]

    # ---- the bundled snapshot (real data, no hand-written expectations) -------------------------------------------
    if len(bundled) != len(data["models"]):
        raise SystemExit("all bundled models must survive clean()")
    if any(value != m.clean(value) for value in bundled.values()):
        raise SystemExit("bundled values are not clean()")
    wanted = ["gpt-5", "gpt-5-mini", "claude-sonnet-4-5", "claude-opus-4-1", "kimi-k3.1-pro",
              "glm-5.2", "MiniMax-M3", "MiniMax-M4", "deepseek-chat", "gemini-2.5-pro"]
    missing = [name for name in wanted if name not in bundled]
    present = [name for name in wanted if name in bundled]
    lookup_models = present + ["vendor/" + present[0], "not-a-real-model-123"]
    bundled_section = {
        "count": len(bundled),
        "efforts_services": len(m.bundled_efforts()),
        "snapshot_sha256": hashlib.sha256(SNAPSHOT.read_bytes()).hexdigest(),
        "snapshot_bytes": len(SNAPSHOT.read_bytes()),
        "wanted_present": present,
        "lookups": {name: m.lookup(name) for name in lookup_models},
        "efforts_lookups": [
            {"api_base": "https://api.moonshot.ai/v1", "model": "kimi-k3.1-pro"},
            {"api_base": "https://open.bigmodel.cn/api/paas/v4", "model": "glm-5.2"},
            {"api_base": "https://api.minimax.io/v1", "model": "MiniMax-M3"},
            {"api_base": "https://api.minimax.cn/v1", "model": "MiniMax-M4"},
            {"api_base": "https://api.openai.com/v1", "model": "gpt-5"},
            {"api_base": "https://api.anthropic.com", "model": "claude-sonnet-4-5"},
            {"api_base": "https://api.example.com", "model": "gpt-5"},
        ],
        "sample_efforts_tables": {
            "api.moonshot.ai": m.bundled_efforts().get("api.moonshot.ai", {}),
            "api.openai.com": m.bundled_efforts().get("api.openai.com", {}),
        },
    }
    bundled_section["efforts_lookups"] = [
        {**case, "expected": m.efforts([m.bundled_efforts()], case["api_base"], case["model"])}
        for case in bundled_section["efforts_lookups"]
    ]

    # Every service in the real `efforts` table, addressed the way a connection would address it. Hosts that do not
    # parse cleanly as a URL authority are skipped rather than made into a parser conformance test.
    def clean_host(host):
        return all(character.isalnum() or character in ".-_$^{}" for character in host)

    real_efforts = []
    for host in sorted(m.bundled_efforts()):
        table = m.bundled_efforts()[host]
        if "." not in host or not table or not clean_host(host):
            continue
        for model in list(table)[:2]:
            real_efforts.append({"api_base": "https://" + host + "/v1", "model": model})
    for provider in ["anthropic", "openai", "azure", "google-vertex", "amazon-bedrock", "xai", "mistral"]:
        table = m.bundled_efforts().get(provider) or {}
        for model in list(table)[:2]:
            real_efforts.append({"api_base": "https://" + provider + "/v1", "model": model})
    bundled_section["real_efforts_lookups"] = [
        {**case, "expected": m.efforts([m.bundled_efforts()], case["api_base"], case["model"])}
        for case in real_efforts
    ]

    document = {
        "source": "E:/Agent/FreeHand/src/freehand/modelmetadata.py @ 7b0523e (FreeHand 0.1.3)",
        "generated_with": f"CPython {sys.version.split()[0]} on {sys.platform}",
        "snapshot": "E:/Agent/FreeHand/src/freehand/model-metadata.json (copied byte-for-byte to "
                    "crates/freehand-core/data/model-metadata.json)",
        "clean": [{"value": value, "expected": m.clean(value)} for value in clean_inputs],
        "capabilities": [{"value": value, "expected": m.capabilities(value)} for value in capabilities_inputs],
        "build": build,
        "effort_levels": effort_levels,
        "clean_efforts": clean_efforts,
        "build_efforts": build_efforts,
        "efforts": efforts,
        "hostnames": hostnames,
        "bundled": bundled_section,
    }
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    # Same shape as the upstream snapshot generator: sorted keys, UTF-8, trailing newline.
    OUTPUT.write_text(json.dumps(document, ensure_ascii=False, sort_keys=True, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {OUTPUT} ({OUTPUT.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
