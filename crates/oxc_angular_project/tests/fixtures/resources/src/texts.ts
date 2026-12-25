export const TEMPLATE = '<p>{{ name }}</p>';
export const STYLES = ['p { color: red }', 'b { color: blue }'];
export const URL = './panel.html';
export const EVENT = 'click';
export enum Style {
  Bold = 'b { font-weight: bold }',
}
export const ANIMATED = `${TEMPLATE}<i animate.leave="a"></i>`;
