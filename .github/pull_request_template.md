## User task and access

Describe the outcome and who may perform it. Link the feature ID in
`integrations/capabilities.json` and the shared implementation.

## Interface checks

Record what you tried and the result in each row. If an interface is unchanged,
explain how you verified its behavior. Mark missing evidence explicitly.

| Interface | Entry point and result |
| --- | --- |
| Native UI | |
| CLI | |
| API or MCP | |
| Skill, Codex plugin and Claude Code mod | |

- [ ] Tried the first use in a clean account or isolated library.
- [ ] Checked refusal, control changes and reconnect where relevant.
- [ ] Ran `python3 tools/check_interfaces.py` and the affected workflow tests.
- [ ] Updated examples, agent handoff notes and any remaining acceptance gaps.
