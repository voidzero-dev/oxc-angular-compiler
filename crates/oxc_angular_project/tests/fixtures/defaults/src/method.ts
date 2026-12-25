/** ngtsc knows nothing of an object with a method. */
export default {
  selector: 'app-method',
  make(name: string) {
    return 'app-' + name;
  },
};
