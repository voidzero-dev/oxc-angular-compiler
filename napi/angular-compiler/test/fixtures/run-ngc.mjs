/**
 * Runs the `ngc` at the first argument once for each `{ cwd, args }` of the second one, in this
 * process, as most of the time of `ngc` is that of its start. Prints what it did as JSON.
 */
const [, , ngc, runs] = process.argv
const outputs = []
for (const [index, { cwd, args }] of JSON.parse(runs).entries()) {
  const output = { stdout: '', stderr: '' }
  console.log = (text) => (output.stdout += `${text}\n`)
  console.error = (text) => (output.stderr += `${text}\n`)
  process.chdir(cwd)
  process.argv = [process.execPath, ngc, ...args]
  // Another module each time. It sets the exit code before it is loaded.
  await import(`${ngc}?${index}`)
  outputs.push({ ...output, code: process.exitCode })
}
process.exitCode = 0
process.stdout.write(JSON.stringify(outputs))
