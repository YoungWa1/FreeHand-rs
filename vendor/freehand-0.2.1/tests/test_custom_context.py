"""The `custom_context` setting: sent at the start of a conversation and at the front of each later turn."""
from __future__ import annotations

import io

import test_server as api
from fakes import FakeResponses, say
from repl_driver import wait_until
from freehand import session

client = api.client


def create(client, tmp_path):
    session.set_trust(tmp_path, True)
    status, made = client.request("/api/sessions", {})
    assert status == 200
    return made["id"], client.hub.controller(made["id"])


def last_user_text(request):
    users = [item for item in request["input"] if item.get("role") == "user"]
    return users[-1]["content"][0]["text"]


def test_setting_is_trimmed_cleared_and_validated(client):
    assert client.request("/api/settings")[1]["values"]["custom_context"] is None
    status, saved = client.request("/api/settings", {"key": "custom_context", "value": "  Keep replies short.  \n"})
    assert status == 200 and saved["values"]["custom_context"] == "Keep replies short."
    assert session.read_settings()["custom_context"] == "Keep replies short."
    cleared = client.request("/api/settings", {"key": "custom_context", "value": "   "})
    assert cleared[0] == 200 and cleared[1]["values"]["custom_context"] is None
    assert "custom_context" not in session.read_settings()
    for value in (1, True, ["x"], {"text": "x"}):
        assert client.request("/api/settings", {"key": "custom_context", "value": value})[0] == 400
    too_long = "x" * (session.CUSTOM_CONTEXT_MAX + 1)
    assert client.request("/api/settings", {"key": "custom_context", "value": too_long})[0] == 400
    assert "custom_context" not in session.read_settings()
    at_limit = "x" * session.CUSTOM_CONTEXT_MAX
    assert client.request("/api/settings", {"key": "custom_context", "value": at_limit})[0] == 200


def test_context_block_puts_the_setting_before_everything_else(tmp_path):
    plain = session.context_block(tmp_path)
    assert "<custom_context>" not in plain and plain.startswith("<context>\n<environment>")
    session.save_setting("custom_context", "  Always answer in French.  ")
    block = session.context_block(tmp_path)
    assert block.startswith("<context>\n<custom_context>\nAlways answer in French.\n</custom_context>\n<environment>")


def test_web_session_sends_it_at_the_start_and_at_the_front_of_each_later_turn(client, tmp_path):
    srv = FakeResponses([[say("First.")], [say("Second.")]])
    try:
        session.save_setting("api_base", srv.url)
        assert client.request("/api/settings", {"key": "custom_context", "value": "Stay brief."})[0] == 200
        _, c = create(client, tmp_path)
        c.send("hello")
        wait_until(lambda: not c.busy, what="the first turn")
        # Read again for each turn: a change in the page reaches a conversation that is already open.
        assert client.request("/api/settings", {"key": "custom_context", "value": "Now be detailed."})[0] == 200
        c.send("again")
        wait_until(lambda: not c.busy, what="the second turn")
    finally:
        srv.close()
    first = last_user_text(srv.requests[0])
    assert first.startswith("<context>\n<custom_context>\nStay brief.\n</custom_context>\n<environment>")
    assert first.endswith("hello")
    assert last_user_text(srv.requests[1]) == "<custom_context>\nNow be detailed.\n</custom_context>\n\nagain"


def test_terminal_session_sends_it_at_the_start_and_at_the_front_of_each_later_turn(tmp_path):
    from rich.console import Console

    from freehand import ui

    srv = FakeResponses([[say("First.")], [say("Second.")]])
    try:
        session.set_trust(tmp_path, True)
        session.save_setting("session_titles", "off")
        session.save_setting("api_base", srv.url)
        session.save_setting("custom_context", "Stay brief.")
        app = ui.Interactive(session.create(tmp_path, interactive=True), tmp_path,
                             console=Console(file=io.StringIO()))
        assert app.send("First")
        assert app.send("Second")
    finally:
        srv.close()
    first = last_user_text(srv.requests[0])
    assert first.startswith("<context>\n<custom_context>\nStay brief.\n</custom_context>\n<environment>")
    assert first.endswith("First")
    assert last_user_text(srv.requests[1]) == "<custom_context>\nStay brief.\n</custom_context>\n\nSecond"


def test_without_the_setting_nothing_changes(client, tmp_path):
    srv = FakeResponses([[say("First.")], [say("Second.")]])
    try:
        session.save_setting("api_base", srv.url)
        _, c = create(client, tmp_path)
        c.send("hello")
        wait_until(lambda: not c.busy, what="the first turn")
        c.send("again")
        wait_until(lambda: not c.busy, what="the second turn")
    finally:
        srv.close()
    assert last_user_text(srv.requests[0]).startswith("<context>\n<environment>\ncwd: ")
    assert last_user_text(srv.requests[1]) == "again"
