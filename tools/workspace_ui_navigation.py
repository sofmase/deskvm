"""Navigate actual visible library controls before the caller invokes its test action."""
import time

SETTINGS = {"starter_prompts", "agent_setup", "feature_guide", "connect", "copies", "connection", "disconnect", "capacity", "parking_storage", "install_browser"}
MORE = {"park", "end", "compare", "fork_copy"}

def reveal(ui, action, identity=""):
    deadline = time.monotonic() + 15
    # Navigation is safe to retry; this helper never sends a domain mutation.
    sent, since = None, 0
    while time.monotonic() < deadline:
        v = ui()
        actions = v["actions"]
        page = v["page"]
        if any(b["action"] == action and b["session"] == identity for b in actions):
            return
        def find(key, target=None):
            return next((b for b in actions if b["action"] == key and b["enabled"]
                         and (target is None or b["session"] == target)), None)
        section = "connections" if action in SETTINGS else "history" if action == "saved_results" else None
        nav = None
        if page == "link" or (page == "detail" and v["selected_workspace"] == identity and section is None):
            if action == "show_detail": return
            if action in MORE and not v["more"]: nav = find("more_actions", identity)
            if not nav:
                # The caller waits for enabled state/version; never widen a linked scope.
                return
        elif page == "detail":
            nav = find("back_history") or find("back_live")
        elif section:
            if page == section:
                if action in {"capacity","parking_storage","install_browser","feature_guide"} and not v["more"]:
                    nav=find("more_actions")
                else: return
            else:
                ui("section", index={"history":1, "connections":2}[section])
                continue
        elif page in ("live", "history", "connections"):
            nav = find("open_detail", identity)
            if not nav:
                other = "history" if page == "live" else "live"
                ui("section", index=1 if other == "history" else 0)
                time.sleep(.08)
                continue
        else:
            raise AssertionError(f"Workspace library is not open: {page}")
        if nav and (sent != nav["tag"] or time.monotonic() - since > 1):
            ui("press", tag=nav["tag"])
            sent, since = nav["tag"], time.monotonic()
        time.sleep(.06)
    raise AssertionError(f"Could not navigate to {action} for {identity} on {page}")
