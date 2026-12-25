/** What the process that type checks and the one that started it say to each other, as JSON. */
import type { TypeCheckChanges, TypeCheckOptions, TypeCheckOutput, TypeCheckResult } from '#binding'

export type TypeCheckRequest = { id: number } & (
  | { type: 'open'; options: TypeCheckOptions }
  | { type: 'update'; changes: TypeCheckChanges }
  | { type: 'check'; output?: TypeCheckOutput }
  | { type: 'close' }
)

/**
 * An answer to the request with this `id`. `result` is only there for a `check`, and `memory`, the
 * bytes that the process uses, too.
 */
export type TypeCheckResponse =
  | { id: number; result?: TypeCheckResult; memory?: number }
  | { id: number; error: string }
