// One launch, one carrier. A timer never replays a claim, even after a reload.
let dir, launch, conversation, generation, pid, version
let pumping = false
let announcing = Promise.resolve()

async function publish($, path, text) {
  const temp = path + '.' + Date.now() + '.tmp'
  await $.fs.write(temp, text)
  await $.fs.rename(temp, path)
}

async function announce($, id) {
  conversation = id
  generation += 1
  const body = JSON.stringify({ pid, session: id, version, generation })
  announcing = announcing.catch(() => {}).then(() => publish($, dir + '/ready', body))
  await announcing
}

async function take($, name) {
  const held = dir + '/held/' + name
  const receipt = dir + '/receipts/' + name.slice(0, -4)
  const finish = result => publish($, receipt, result)
  const refuse = async reason => {
    const id = await $.session.id()
    if (conversation !== id) await announce($, id)
    await announcing
    return finish(reason)
  }
  const seen = await $.session.id()
  const stamp = generation
  await $.fs.rename(dir + '/inbox/' + name, held)
  const body = await $.fs.read(held)
  const at = body.indexOf('\n')
  if (at < 1) return
  const head = JSON.parse(body.slice(0, at))
  const text = body.slice(at + 1)
  if (head.launch !== launch || head.conversation !== seen || head.generation !== stamp) return refuse('stale')
  const current = await $.session.id()
  if (head.launch !== launch || head.conversation !== current || current !== conversation || head.generation !== generation) {
    return refuse('stale')
  }
  $.prompt.submit({ text, wait: false }).then(
    answer => answer.drop ? refuse('drop ' + answer.drop) : finish('ok'),
    () => finish('unknown')
  ).catch(() => {})
}

async function tick($) {
  if (pumping) return
  pumping = true
  try {
    const id = await $.session.id()
    if (conversation !== id) await announce($, id)
    const names = (await $.fs.list(dir + '/inbox')).map(file => file.name).sort()
    for (const name of names) {
      if (/^[0-9]+-[a-f0-9-]+\.msg$/.test(name)) await take($, name)
    }
  } finally {
    pumping = false
  }
}

export function register(on) {
  on('session.start', async ($, event, next) => {
    const result = await next(event)
    dir = await $.env.get('AE_DIRECT_DIR')
    if (!dir) return result
    launch = dir.slice(dir.lastIndexOf('.') + 1)
    pid = Number((await $.process.hookEnv()).CLAUDE_PID)
    version = (await $.session.version()).version
    generation = Date.now()
    try {
      const prior = JSON.parse(await $.fs.read(dir + '/ready'))
      if (Number.isSafeInteger(prior.generation)) generation = Math.max(generation, prior.generation)
    } catch {}
    await announce($, await $.session.id())
    $.clock.every(250, async () => { try { await tick($) } catch {} })
    return result
  })
}
