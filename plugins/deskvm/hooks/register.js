import { manifestNotice, developmentNotice, handoff, payload, profileNotice } from '../handoff.mjs'

// Session-local observations only. Never persist a question, answer, key or lease.
export function register(on) {
  const runs = new Map()
  let disposable

  on('session.start', async ($, e, next) => {
    runs.clear()
    disposable = undefined
    await $.command.register({
      name: 'deskvm-status',
      description: 'Show the last DeskVM results and links seen in this chat'
    })
    return next(e)
  })

  on('tool.call', { tool: /^mcp__(?:plugin_deskvm_)?deskvm__(acquire_workspace|workspace_manifest|workspace_profile|run_in_vm|ask_workspace_human|workspace_decision|workspace_status)$/ }, async ($, e, next) => {
    const reply = await next(e)
    const tool = e.tool.replace('mcp__plugin_deskvm_deskvm__', 'mcp__deskvm__')
    if (tool === 'mcp__deskvm__workspace_manifest') {
      const notice = manifestNotice(reply)
      if (notice) $.ui.log(notice.message + '. ' + notice.hint)
      return reply
    }
    if (tool === 'mcp__deskvm__workspace_profile'  || tool === 'mcp__deskvm__acquire_workspace') {
      const notice = tool.endsWith('__workspace_profile') ? profileNotice(reply) : developmentNotice(e, reply)
      if (notice) $.ui.log(notice.message + '. ' + notice.hint)
      return reply
    }
    if (tool === 'mcp__deskvm__run_in_vm') {
      const result = payload(reply)
      disposable = result?.outcome === 'exited' && Number.isInteger(result.exit_code)
        ? 'Disposable guest exited with code ' + result.exit_code
        : 'Disposable guest exit unconfirmed'
      return reply
    }

    const notice = handoff(tool, e, reply)
    if (!notice) return reply
    const previous = runs.get(notice.run)
    if (previous && previous.version >= notice.version) return reply
    runs.delete(notice.run)
    runs.set(notice.run, notice)
    if (runs.size > 16) runs.delete(runs.keys().next().value)
    $.ui.invalidate('ui.render')
    $.ui.log(notice.message + (notice.waiting ? " · Viewing keeps control unchanged" : ""))
    return reply
  })

  on('command.run', { command: 'deskvm-status' }, async () => {
    const lines = []
    if (disposable) lines.push(disposable)
    for (const item of Array.from(runs.values()).reverse()) {
      lines.push(item.run.slice(-8) + ' · ' + item.message)
    }
    return { text: lines.length
      ? 'Last observed in this chat. Check DeskVM for current access.\n' + lines.join('\n')
      : 'No DeskVM results yet. Try the DeskVM handoff demo or run_in_vm.' }
  })

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const count = Array.from(runs.values()).filter(item => item.waiting).length
    if (!count) return next(e)
    const { Text } = $.ui.resolve(e)
    return Text({ children: ['DeskVM · ' + count + ' awaiting review · /deskvm-status'] })
  })
}
