import { Known } from './known';

function make(name: string) {
  return 'app-' + name;
}

export default {
  selector: 'app-object',
  host: { role: 'button', '(click)': 'click()' },
  imports: [Known],
  toLength: (value: string) => value.length,
  make,
};
