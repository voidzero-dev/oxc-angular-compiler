export const PREFIX = 'app';
export const EVENT = 'click';
export const TITLE = 'title';
export const names = { main: 'main', 'side-bar': 'side', deep: [{ x: 'deep' }] } as const;
export enum Kind {
  Row = 'row',
  Cell = `${PREFIX}-cell`,
  First = 0,
  Second,
}
export const { main: MAIN, deep: [{ x: DEEP }] } = names;
export const [, SECOND, ...REST] = ['one', 'two', 'three', 'four'];
