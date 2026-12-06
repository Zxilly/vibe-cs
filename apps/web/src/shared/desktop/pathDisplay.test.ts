import { describe, expect, it } from 'vitest';

import { stripVerbatimPaths } from './pathDisplay';

describe('stripVerbatimPaths', () => {
  it('strips standard Windows verbatim drive prefixes', () => {
    expect(stripVerbatimPaths('cannot open \\\\?\\C:\\Users\\alice\\demo.dem')).toBe(
      'cannot open C:\\Users\\alice\\demo.dem',
    );
  });

  it('converts verbatim UNC prefixes back to regular UNC paths', () => {
    expect(stripVerbatimPaths('\\\\?\\UNC\\server\\share\\match.dem')).toBe(
      '\\\\server\\share\\match.dem',
    );
  });

  it('strips multiple verbatim paths in one error message', () => {
    expect(
      stripVerbatimPaths('copy \\\\?\\D:\\in\\a.dem to \\\\?\\E:\\out\\b.dem failed'),
    ).toBe('copy D:\\in\\a.dem to E:\\out\\b.dem failed');
  });

  it('leaves ordinary paths and strings unchanged', () => {
    expect(stripVerbatimPaths('C:\\Demos\\mirage.dem')).toBe('C:\\Demos\\mirage.dem');
    expect(stripVerbatimPaths('本地服务未启动')).toBe('本地服务未启动');
  });
});
