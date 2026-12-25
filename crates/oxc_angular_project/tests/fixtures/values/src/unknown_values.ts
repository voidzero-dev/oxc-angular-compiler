import { VERSION } from '@angular/core';

declare function load(): string;

/** What nobody knows before the program runs. */
export const LOADED = load();
export const OPTIONS = { alias: load(), required: load() as any };
export const HOST = { role: load(), 'data-version': VERSION.full, '(click)': 'name' };
export const LISTENER = { role: load(), '(click)': load() };
export const hostOf = (role: string) => ({ role: role + load() });
export const role = () => ({ role: load() });
