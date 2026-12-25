import { Directive, Pipe, PipeTransform } from '@angular/core';

@Pipe({ name: 'shout', pure: false })
export class Shout implements PipeTransform {
  transform(value: string): string {
    return value.toUpperCase();
  }
}

@Pipe({ name: 'whisper' })
export class Whisper implements PipeTransform {
  transform(value: string): string {
    return value.toLowerCase();
  }
}

@Directive({ selector: 'p' })
export class Paragraph {}
