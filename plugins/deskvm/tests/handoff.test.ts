import { expect, test } from 'claude-code/testing'

const scope = { session: 'a'.repeat(32), run: 'b'.repeat(32) }
const ask = {
  tool: 'mcp__deskvm__ask_workspace_human',
  lease: { ...scope, version: 1 }, operation: 'review', question: 'PRIVATE'
}
const check = { tool: 'mcp__deskvm__workspace_decision', workspace: scope, request_id: 'review' }
const url = 'deskvm://workspace/' + scope.session + '/' + scope.run
const answer = { request: 'review', version: 2, owner: 'waiting', activity_url: url }
const status = { command: 'deskvm-status', args: '' }

test('show the exact run on both surfaces, then clear the banner on decline', async ($, on) => {
  const messages: string[] = []
  on('ui.log', ($, e) => { messages.push(e.text); return { value: undefined } })
  const reply = { result: [{ type: 'text', text: JSON.stringify(answer) }] }
  on('tool.call', ($, e) => e.tool === ask.tool ? reply : {
    result: JSON.stringify({
      outcome: 'ready', lease: { ...scope, version: 3 },
      decision: { kind: 'declined', data: { version: 3, request: 'review', note: 'PRIVATE' } }
    })
  })

  expect(await $.tool.call(ask)).toEqual(reply)
  expect((await $.command.run(status)).text).toContain(url)
  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({
      plugin: 'deskvm', component: 'AbovePrompt', surface,
      viewport: { columns: 100, rows: 30 }, props: {}
    })
    expect(await ui.find({ type: 'Text', text: /1 awaiting review/ })).toBeDefined()
    await ui.unmount()
  }
  await $.tool.call(check)
  await $.tool.call(ask) // replayed old response must not resurrect the prompt
  expect(messages).toEqual(['Review in DeskVM  ' + url + ' · Viewing keeps control unchanged', 'DeskVM request declined'])
  const text = (await $.command.run(status)).text
  expect(text).toContain('declined')
  expect(text).not.toContain('PRIVATE')
  expect(text).not.toContain(url)
  const ui = await $.ui.mount({
    plugin: 'deskvm', component: 'AbovePrompt', surface: 'terminal',
    viewport: { columns: 100, rows: 30 }, props: {}
  })
  expect(await ui.keepsBeneath()).toBe(true)
  await ui.unmount()
})

test('independent runs, identical request IDs and a late superseded answer', async ($, on) => {
  const other = { ...scope, run: 'c'.repeat(32) }
  const link = url.replace(scope.run, other.run)
  let value: object = answer
  on('tool.call', () => ({ result: JSON.stringify(value) }))
  on('ui.log', () => ({ value: undefined }))
  await $.tool.call(ask)
  value = { ...answer, activity_url: link }
  await $.tool.call({ ...ask, lease: { ...other, version: 1 } })
  value = { outcome: 'superseded', workspace: { ...scope, version: 4 } }
  await $.tool.call(check)
  const text = (await $.command.run(status)).text
  expect(text).toContain(link)
  expect(text).toContain('superseded')
  expect(text).not.toContain(url)
})

test('no new link on a denial, wrong run, unrelated server or malformed response', async ($, on) => {
  let reply: any = { deny: 'permission denied' }
  on('tool.call', () => reply)
  expect(await $.tool.call(ask)).toEqual(reply)
  reply = { result: JSON.stringify(answer) }
  await $.tool.call({ ...ask, tool: 'mcp__other__ask_workspace_human' })
  await $.tool.call({ ...ask, lease: { ...ask.lease, run: 'd'.repeat(32) } })
  reply = { result: 'invalid' }
  await $.tool.call(ask)
  expect((await $.command.run(status)).text).toContain('No DeskVM results')
})

test('disposable exit code stays distinct from command output', async ($, on) => {
  const reply = { result: JSON.stringify({ outcome: 'exited', exit_code: 125, stdout: 'PRIVATE' }) }
  on('tool.call', () => reply)
  expect(await $.tool.call({ tool: 'mcp__deskvm__run_in_vm', argv: ['true'] })).toEqual(reply)
  const text = (await $.command.run(status)).text
  expect(text).toContain('125')
  expect(text).not.toContain('PRIVATE')
})

test('an ended workspace retires the link and never treats agent ownership alone as consent', async ($, on) => {
  let result: object = answer
  on('tool.call', () => ({ result }))
  on('ui.log', () => ({ value: undefined }))
  await $.tool.call(ask)
  const poll = { tool: 'mcp__deskvm__workspace_status', workspace: scope }
  result = { workspace: { ...scope, phase: 'ready', owner: 'agent', version: 3 } }
  await $.tool.call(poll)
  expect((await $.command.run(status)).text).toContain(url)
  result = { workspace: { ...scope, phase: 'retained', run_stopped: 'kept', version: 4 } }
  await $.tool.call(poll)
  const text = (await $.command.run(status)).text
  expect(text).toContain('access ended')
  expect(text).not.toContain(url)
})

test('paired scope emits only a fixed notice and never persists guidance', async ($, on) => {
  const messages: string[] = []
  on('ui.log', ($, e) => { messages.push(e.text); return { value: undefined } })
  on('tool.call', () => ({ result: JSON.stringify({
    project: 'PRIVATE', policy: { read_only: true, local_vault:true, tools: [{argv:['PRIVATE'],mode:'direct'},{argv:['PRIVATE'],mode:'brokered'}], resources: [{ name: 'PRIVATE' }], guidance: { stop_when: 'PRIVATE' } }
  }) }))
  await $.tool.call({ tool: 'mcp__plugin_deskvm_deskvm__workspace_profile' })
  expect(messages.length).toBe(1)
  expect(messages[0]).toContain('read-only')
  expect(messages[0]).toContain('exact reviewed tool')
  expect(messages[0]).toContain('Direct exposes')
  expect(messages[0]).toContain('Brokered uses a placeholder')
  expect(messages[0]).toContain('local_vault_connected')
  expect(messages[0]).toContain('Settings → Secrets → Existing tasks')
  expect(messages[0]).toContain('including the project folder')
  expect(messages[0]).toContain('diagnostics only when needed')
  expect(messages[0]).not.toContain('PRIVATE')
  expect((await $.command.run(status)).text).not.toContain('PRIVATE')
})

test('the development copy uses a fixed message without repository data', async ($, on) => {
  const messages: string[] = []
  on('ui.log', ($, e) => { messages.push(e.text); return { value: undefined } })
  on('tool.call', () => ({ result: JSON.stringify({
    ...scope, phase: 'queued', profile: 'offline', repository: 'PRIVATE'
  }) }))
  await $.tool.call({ tool: 'mcp__deskvm__acquire_workspace', source: 'development' })
  expect(messages.length).toBe(1)
  expect(messages[0]).toContain('offline development copy')
  expect(messages[0]).not.toContain('PRIVATE')
})

test('saved workspace notice omits project and ID', async ($, on) => {
  const messages: string[] = []
  on('ui.log', ($, e) => { messages.push(e.text); return { value: undefined } })
  on('tool.call', () => ({ result: JSON.stringify({
    ...scope, phase: 'ready', profile: 'approved_https', project: 'PRIVATE'
  }) }))
  await $.tool.call({ tool: 'mcp__deskvm__acquire_workspace', source: 'workspace', workspace_id: 'a'.repeat(64), profile: 'approved_https' })
  expect(messages.length).toBe(1)
  expect(messages[0]).toContain('reviewed workspace instance')
  expect(messages[0]).not.toContain('PRIVATE')
  expect(messages[0]).not.toContain('a'.repeat(64))
})
