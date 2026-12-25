export const name = 'a';
export const alias = 'fromModule';
export const transform = function (value: string | number) {
  return `${value}`;
};
export const byShorthand: any = { name: 'b', transform };
