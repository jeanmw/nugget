import { describe, it, expect } from 'vitest';
import { extractJsonObject } from '../routes/modes.js';

describe('extractJsonObject', () => {
  it('returns a clean object unchanged', () => {
    expect(extractJsonObject('{"a":1}')).toBe('{"a":1}');
  });

  it('strips a prose preamble before the object (the actual failure mode)', () => {
    const text =
      "I can't guarantee live tax data, but here's a compiled mode:\n{\"label\":\"Tax Advisor\"}";
    expect(extractJsonObject(text)).toBe('{"label":"Tax Advisor"}');
  });

  it('strips trailing commentary after the object', () => {
    expect(extractJsonObject('{"a":1}\n\nLet me know if you want changes.')).toBe('{"a":1}');
  });

  it('handles nested objects', () => {
    expect(extractJsonObject('prefix {"a":{"b":2},"c":3} suffix')).toBe('{"a":{"b":2},"c":3}');
  });

  it('is string-aware — braces inside string values do not throw off depth', () => {
    expect(extractJsonObject('{"note":"use { and } carefully"}')).toBe(
      '{"note":"use { and } carefully"}',
    );
  });

  it('handles escaped quotes inside strings', () => {
    const s = '{"note":"say \\"hi\\" }"}';
    expect(extractJsonObject(s)).toBe(s);
  });

  it('returns null when there is no object at all', () => {
    expect(extractJsonObject('no json here at all')).toBeNull();
  });

  it('returns null for a truncated / unbalanced object', () => {
    expect(extractJsonObject('{"a":1,"b":')).toBeNull();
  });
});
