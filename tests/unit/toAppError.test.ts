import { describe, expect, it } from 'vitest';
import { toAppError } from '../../src/api/ipc';

describe('toAppError', () => {
  it('passes through structured AppError', () => {
    expect(
      toAppError({ code: 'x', message: 'm', suggestion: 's' }),
    ).toEqual({ code: 'x', message: 'm', suggestion: 's' });
  });
  it('fills missing fields', () => {
    expect(toAppError({ message: 'm' })).toEqual({
      code: 'unknown',
      message: 'm',
      suggestion: null,
    });
  });
  it('wraps string and Error', () => {
    expect(toAppError('boom')).toEqual({
      code: 'unknown',
      message: 'boom',
      suggestion: null,
    });
    expect(toAppError(new Error('bad')).message).toBe('bad');
  });
});
