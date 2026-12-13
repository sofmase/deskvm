import { readFileSync } from 'node:fs'
import { manifestNotice, developmentNotice, handoff, profileNotice } from '../handoff.mjs'

let event
try {
  event = JSON.parse(readFileSync(0, 'utf8'))
} catch {
  // Missing or malformed event. No feedback.
}
if (event?.hook_event_name === 'PostToolUse') {
  const name = event.tool_name?.replace('mcp__plugin_deskvm_deskvm__', 'mcp__deskvm__')
  const notice = name === 'mcp__deskvm__workspace_manifest'
    ? manifestNotice(event.tool_response)
    : name === 'mcp__deskvm__workspace_profile'
    ? profileNotice(event.tool_response)
    : name === 'mcp__deskvm__acquire_workspace'
      ? developmentNotice(event.tool_input, event.tool_response)
      : handoff(name, event.tool_input, event.tool_response)
  if (notice) {
    console.log(JSON.stringify({
      systemMessage: notice.message,
      hookSpecificOutput: { hookEventName: 'PostToolUse', additionalContext: notice.hint }
    }))
  }
}
