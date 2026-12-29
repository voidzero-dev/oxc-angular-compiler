/** What a string is worth. */
interface Worth {}

export default function (value: string | Worth): number {
  return +(value as string);
}
