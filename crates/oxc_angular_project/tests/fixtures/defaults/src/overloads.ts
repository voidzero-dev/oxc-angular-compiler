export default function (value: string): string;
export default function (value: number): string;
export default function (value: unknown) {
  return 'app-' + value;
}
