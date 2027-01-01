// ae keeps the state of this start in one file: ids, a phase, a class word and a time. It never
// keeps text of the conversation, never answers for a hook, and never delays a turn.
const LOGIN = ['authentication_failed', 'oauth_org_not_allowed', 'account_on_hold', 'verification_required', 'cloud_credential_error']

let dir, pid
let [session, prompt, phase, kind] = ['', '', '', '']
let back = null // the layers that a question or a compaction stands over
let count = 0
let chain = Promise.resolve()

// Writes land in the order of the events; each record is taken when its event arrives.
function save($) {
  if (!session || !phase) return chain
  const record = { v: 1, n: ++count, pid: 0, session, prompt, phase, class: kind, at: Date.now() }
  chain = chain.then(async () => {
    if (!dir || !pid) {
      dir = await $.env.get('AE_HOOKSTATE_DIR')
      pid = Number((await $.process.hookEnv()).CLAUDE_PID)
    }
    if (!dir || !pid) return
    await $.fs.write(dir + '/state.tmp', JSON.stringify({ ...record, pid }))
    await $.fs.rename(dir + '/state.tmp', dir + '/state')
  }).catch(() => {})
  return chain
}

function set($, next, word = '') {
  phase = next
  kind = word
  back = null
  return save($)
}

function over($, next, word = '') {
  // Two checks can come back to back. Each request starts its own timeout.
  if (phase === next && kind === word && word !== 'bypass') return
  if (phase !== next) back = [phase, kind, back]
  phase = next
  kind = word
  save($)
}

// What an event ends is the top layer or lies under a question that stands over it.
function under($, was) {
  if (phase !== was) back = without(back, was)
  else if (back) {
    ;[phase, kind, back] = back
    save($)
  }
}

const without = (layers, was) => {
  if (!layers) return layers
  return layers[0] === was ? layers[2] : [layers[0], layers[1], without(layers[2], was)]
}

// An event of a subagent is not the seat's state.
const sub = (event) => Boolean(event.agent_id || event.agentId)

// The ids of an event of the main thread. Only the event of a turn names the turn: a compaction
// carries the id of its command.
function mine(event, turn) {
  if (sub(event)) return false
  session = event.session_id
  if (turn) prompt = event.prompt_id ?? prompt
  return true
}

export function register(on) {
  on('classic.SessionStart', async ($, event, next) => {
    if (event.source !== 'compact' && mine(event)) {
      prompt = ''
      set($, 'ended')
    }
    return next(event)
  })

  // A hook of the person can block a prompt or a stop: the old phase stays until the answer.
  on('classic.UserPromptSubmit', async ($, event, next) => {
    const result = await next(event)
    if (result?.block === undefined && mine(event, true)) set($, 'running')
    return result
  })

  on('classic.Stop', async ($, event, next) => {
    const result = await next(event)
    if (result?.block !== undefined || !mine(event, true)) return result
    // A subagent can ask while the main turn ends: the question stays on top.
    if (phase === 'asks') back = ['ended', '', null]
    else set($, 'ended')
    return result
  })

  on('classic.StopFailure', async ($, event, next) => {
    const word = event.error === 'rate_limit' ? 'limit' : LOGIN.includes(event.error) ? 'login' : 'api'
    if (mine(event, true)) set($, 'failed', word)
    return next(event)
  })

  on('classic.Interrupt', async ($, event, next) => {
    if (mine(event, true)) set($, event.reason === 'permission_denied' ? 'refused' : 'interrupted')
    return next(event)
  })

  on('classic.PermissionRequest', async ($, event, next) => {
    const mode = event.permission_mode === 'bypassPermissions' ? 'bypass' : 'permission'
    if (mine(event, true)) over($, 'asks', event.tool_name === 'AskUserQuestion' ? 'question' : mode)
    return next(event)
  })

  on('classic.PreCompact', async ($, event, next) => {
    if (mine(event)) over($, 'compacting')
    return next(event)
  })

  on('classic.PostCompact', async ($, event, next) => {
    if (mine(event)) under($, 'compacting')
    return next(event)
  })

  on('classic.SessionEnd', async ($, event, next) => {
    if (mine(event)) await set($, 'gone')
    return next(event)
  })

  // It names the questions that no hook names, and it is the one sign that a question was answered.
  on('session.state', async ($, event, next) => {
    if (sub(event)) return next(event)
    if (event.status !== 'waiting') under($, 'asks')
    else if (phase !== 'asks') over($, 'asks', event.waitingFor === 'permission prompt' ? 'permission' : 'question')
    return next(event)
  })
}
