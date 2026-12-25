import { Shown } from './parts';

/** The first export leads nowhere, and still hides the one of that name in `parts`. */
export { Missing as Hidden } from './parts';
export * from './parts';
export default { shown: [Shown] };
