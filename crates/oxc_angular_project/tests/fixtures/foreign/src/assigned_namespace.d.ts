declare namespace library {
  const version: string;
  enum Kind {
    First = 'first',
  }
  class Known {
    static of: string;
  }
}
export = library;
