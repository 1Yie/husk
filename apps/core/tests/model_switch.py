"""Same model name, different endpoints and prices, including a Core restart."""
import time


def exercise(Window, root, calls):
    window = Window(root=str(root), new_window=True)
    target = dict(path=str(root), id=window.session["selection"]["active"])
    confirmation = {"after_changes": True}
    expected = []

    def confirm(w, provider, permission):
        info = w.call("model_info", **target, payload=confirmation)
        assert (info["active_provider"], info["active_model"]) == (provider, "m"), info
        assert info["active_permission_mode"] == permission, info
        rates = {m["provider"]: (m["cost"]["input"], m["cost"]["output"])
                 for m in info["models"] if m["model"] == "m"}
        assert rates == {"test": (125, 250), "alternate": (500, 1000)}, rates
        assert "local-test-secret" not in str(info) and "alternate-secret" not in str(info)

    def select(provider, permission):
        window.call("command", **target, payload={"SetModel": {"provider": provider, "model": "m"}})
        window.call("command", **target, payload={"SetPermissionMode": {"mode": permission}})
        # This is the first-send barrier. No sleep or polling between setting
        # the preference, reading its actual value and sending the request.
        confirm(window, provider, permission)

    def turn(w, key, provider, total):
        message = dict(**target, request_id=key, payload={"Prompt": {"text": key}})
        turn_id = w.call("command", **message)["turn"]
        deadline = time.monotonic() + 10
        while True:
            receipt = w.call("receipt", **target, request_id=key)
            assert receipt["turn"] == turn_id and receipt["state"] in ("accepted", "completed"), receipt
            if receipt["state"] == "completed" and not w.call("stream_status", **target)["stream"]["running"]:
                break
            assert time.monotonic() < deadline, (key, receipt)
            time.sleep(.04)
        assert w.call("command", **message)["turn"] == turn_id
        expected.append((provider, "m", key, True))
        assert calls == expected, calls
        view = w.call("recover_view", **target)
        usage = view["usage"]
        assert (usage["provider"], usage["model"]) == (provider, "m"), usage
        assert (usage["prompt"], usage["completion"]) == (1000, 500), usage
        assert usage["session_cost"] == {"total": total, "partial": False}, usage
        assert [(row["role"], row["content"]) for row in view["history"] if row["role"] != "system"] == [
            row for name, _, text, _ in expected
            for row in (("user", text), ("assistant", name + " answered " + text))]
        while True:
            event = w.event("Custom")
            custom = event["event"]["Custom"]
            if custom["kind"] == "husk:session_cost":
                assert event["root"] == target["path"] and event["session"] == target["id"]
                assert custom["payload"] == usage["session_cost"]
                break
            assert time.monotonic() < deadline
        return view

    window.call("model_info", path=str(root), id=target["id"] + 1, payload=confirmation, error=True)
    window.call("model_info", path=str(root.parent), id=target["id"], payload=confirmation, error=True)
    select("alternate", "readOnly")
    first = turn(window, "meter-first", "alternate", 1.0)
    select("test", "default")
    assert window.call("recover_view", **target)["usage"] == first["usage"]
    second = turn(window, "meter-second", "test", 1.25)
    select("alternate", "readOnly")
    # A later picker change must not reprice or relabel the last response.
    saved = window.call("recover_view", **target)
    assert saved["usage"] == second["usage"]
    window.disconnect()

    def recover():
        reopened = Window(root=str(root), id=target["id"])
        confirm(reopened, "alternate", "readOnly")
        view = reopened.call("recover_view", **target)
        assert view["usage"] == saved["usage"] and view["history"] == saved["history"]
        assert calls == expected
        turn(reopened, "meter-third", "alternate", 2.25)
        reopened.disconnect()
        print("Same-name provider switch, first-send settings and cold-start billing OK")

    return recover
