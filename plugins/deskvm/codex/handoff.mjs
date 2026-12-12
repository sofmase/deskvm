import { readFileSync } from 'node:fs'
import { handoff } from '../handoff.mjs'

let event
try {
  event = JSON.parse(readFileSync(0, 'utf8'))
} catch {
  // Missing or malformed event. No feedback.
}
if (event?.hook_event_name === 'PostToolUse') {
  const notice = handoff(event.tool_name, event.tool_input, event.tool_response)
  if (notice) {
    console.log(JSON.stringify({
      systemMessage: notice.message,
      hookSpecificOutput: { hookEventName: 'PostToolUse', additionalContext: notice.hint }
    }))
  }
}
