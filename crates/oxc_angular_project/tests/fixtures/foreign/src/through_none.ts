import * as assigned from './assigned';
import * as missing from './missing';
import * as plain from './plain';
import * as script from './script';

/** What nobody knows, as constants of another file. */
export const PLAIN = plain.version;
export const OF_MISSING = missing.version;
export const SCRIPT = script;
export const ASSIGNED = assigned;
export const OF_ASSIGNED = assigned.version;
export const HOST = { 'data-version': plain.version, 'data-other': missing.version };

export { version } from './plain';
export { version as ofMissing } from './missing';
export * as plain from './plain';
export * as script from './script';
export * as assigned from './assigned';
export * as Known from './assigned_class';
