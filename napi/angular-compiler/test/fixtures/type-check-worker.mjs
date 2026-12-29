/**
 * Stands in for the script that type checks. What it does is in the texts of the files that it
 * gets: the last one is a list of commands. A result has all texts so far as its `text`, or the
 * paths.
 */
let files = {}

process.on('disconnect', () => process.exit())
process.on('message', async (request) => {
  const { id, type } = request
  if (type === 'close') process.exit()
  Object.assign(files, (request.changes ?? request.options)?.files)
  if (type !== 'check') return process.send({ id })
  const commands = Object.values(files).at(-1)?.split(' ') ?? []
  for (const command of commands) {
    if (command === 'slow') await new Promise((resolve) => setTimeout(resolve, 300))
    if (command === 'crash') {
      process.stderr.write('thread panicked at the disco\n')
      if (process.platform === 'win32') process.exit(134)
      process.kill(process.pid, 'SIGABRT')
    }
    if (command === 'memory') {
      process.stderr.write('memory allocation of 8 bytes failed\n')
      process.exit(134)
    }
    if (command === 'error') return process.send({ id, error: 'something went wrong' })
  }
  const found = commands.includes('paths') ? Object.keys(files) : Object.values(files)
  process.send({
    id,
    result: { text: `${process.pid} ${found.join()}` },
    memory: commands.includes('grow') ? 2 ** 31 : 2 ** 28,
  })
})
