import type { ShikiTransformer, ThemedToken } from '@shikijs/types';

type TokenKind =
  | 'plain'
  | 'comment'
  | 'key'
  | 'operator'
  | 'keyword'
  | 'variable'
  | 'function'
  | 'tag'
  | 'option'
  | 'string'
  | 'number'
  | 'escape'
  | 'variant'
  | 'brace';

const PALETTE: Record<Exclude<TokenKind, 'plain'>, { light: string; dark: string }> = {
  comment: { light: '#6A737D', dark: '#6A737D' },
  key: { light: '#005CC5', dark: '#79B8FF' },
  operator: { light: '#D73A49', dark: '#F97583' },
  keyword: { light: '#D73A49', dark: '#F97583' },
  variable: { light: '#E36209', dark: '#FFAB70' },
  function: { light: '#6F42C1', dark: '#B392F0' },
  tag: { light: '#22863A', dark: '#85E89D' },
  option: { light: '#005CC5', dark: '#79B8FF' },
  string: { light: '#032F62', dark: '#9ECBFF' },
  number: { light: '#005CC5', dark: '#79B8FF' },
  escape: { light: '#005CC5', dark: '#79B8FF' },
  variant: { light: '#6F42C1', dark: '#B392F0' },
  brace: { light: '#6A737D', dark: '#8B949E' },
};

function makeToken(content: string, offset: number, kind: TokenKind): ThemedToken {
  if (kind === 'plain') {
    return { content, offset };
  }
  const colors = PALETTE[kind];
  return {
    content,
    offset,
    htmlStyle: {
      '--shiki-light': colors.light,
      '--shiki-dark': colors.dark,
    },
  };
}

function pushToken(out: ThemedToken[], content: string, offset: number, kind: TokenKind) {
  if (!content) return;
  out.push(makeToken(content, offset, kind));
}

function tokenizePlaceholderInner(text: string, baseOffset: number, out: ThemedToken[]) {
  let i = 0;
  const len = text.length;

  while (i < len) {
    // Whitespace
    const wsMatch = text.slice(i).match(/^\s+/);
    if (wsMatch) {
      pushToken(out, wsMatch[0], baseOffset + i, 'plain');
      i += wsMatch[0].length;
      continue;
    }

    // Markup open/close tag: #name or /name
    if ((text[i] === '#' || text[i] === '/') && i === 0) {
      const tagMatch = text.slice(i).match(/^[#/][A-Za-z_][A-Za-z0-9_.:-]*/);
      if (tagMatch) {
        pushToken(out, tagMatch[0], baseOffset + i, 'tag');
        i += tagMatch[0].length;
        continue;
      }
    }

    // Standalone markup closing slash `/` at the end of placeholder
    if (text[i] === '/' && i === len - 1) {
      pushToken(out, '/', baseOffset + i, 'tag');
      i += 1;
      continue;
    }

    // Variable: $name
    if (text[i] === '$') {
      const varMatch = text.slice(i).match(/^\$[A-Za-z_][A-Za-z0-9_.-]*/);
      if (varMatch) {
        pushToken(out, varMatch[0], baseOffset + i, 'variable');
        i += varMatch[0].length;
        continue;
      }
    }

    // Function: :name
    if (text[i] === ':') {
      const fnMatch = text.slice(i).match(/^:[A-Za-z_][A-Za-z0-9_.:-]*/);
      if (fnMatch) {
        pushToken(out, fnMatch[0], baseOffset + i, 'function');
        i += fnMatch[0].length;
        continue;
      }
    }

    // Quoted literal: |...|
    if (text[i] === '|') {
      let end = i + 1;
      while (end < len) {
        if (text[end] === '\\' && end + 1 < len) {
          end += 2;
          continue;
        }
        if (text[end] === '|') {
          end += 1;
          break;
        }
        end += 1;
      }
      pushToken(out, text.slice(i, end), baseOffset + i, 'string');
      i = end;
      continue;
    }

    // Option pair: key=value
    const optMatch = text.slice(i).match(/^([A-Za-z_][A-Za-z0-9_.:-]*)(=)/);
    if (optMatch) {
      pushToken(out, optMatch[1], baseOffset + i, 'option');
      i += optMatch[1].length;
      pushToken(out, optMatch[2], baseOffset + i, 'operator');
      i += optMatch[2].length;

      // Option value
      if (i < len) {
        if (text[i] === '$') {
          const valVar = text.slice(i).match(/^\$[A-Za-z_][A-Za-z0-9_.-]*/);
          if (valVar) {
            pushToken(out, valVar[0], baseOffset + i, 'variable');
            i += valVar[0].length;
            continue;
          }
        } else if (text[i] === '|') {
          let end = i + 1;
          while (end < len) {
            if (text[end] === '\\' && end + 1 < len) {
              end += 2;
              continue;
            }
            if (text[end] === '|') {
              end += 1;
              break;
            }
            end += 1;
          }
          pushToken(out, text.slice(i, end), baseOffset + i, 'string');
          i = end;
          continue;
        } else {
          const valLit = text.slice(i).match(/^[^\s}]+/);
          if (valLit) {
            const isNum = /^-?\d+(\.\d+)?$/.test(valLit[0]);
            pushToken(out, valLit[0], baseOffset + i, isNum ? 'number' : 'string');
            i += valLit[0].length;
            continue;
          }
        }
      }
      continue;
    }

    // Numeric literal
    const numMatch = text.slice(i).match(/^-?\d+(?:\.\d+)?(?=\s|$)/);
    if (numMatch) {
      pushToken(out, numMatch[0], baseOffset + i, 'number');
      i += numMatch[0].length;
      continue;
    }

    // Fallback word / symbol
    const fallback = text.slice(i).match(/^[^\s]+/);
    if (fallback) {
      pushToken(out, fallback[0], baseOffset + i, 'plain');
      i += fallback[0].length;
      continue;
    }

    pushToken(out, text[i], baseOffset + i, 'plain');
    i += 1;
  }
}

function tokenizePattern(text: string, baseOffset: number, out: ThemedToken[]) {
  let i = 0;
  const len = text.length;
  let plainStart = 0;

  const flushPlain = (end: number) => {
    if (end > plainStart) {
      pushToken(out, text.slice(plainStart, end), baseOffset + plainStart, 'plain');
    }
  };

  while (i < len) {
    // Escape sequence: \\, \{, \}, \|
    if (text[i] === '\\' && i + 1 < len && /[\\{}|]/.test(text[i + 1])) {
      flushPlain(i);
      pushToken(out, text.slice(i, i + 2), baseOffset + i, 'escape');
      i += 2;
      plainStart = i;
      continue;
    }

    // Placeholder: {...}
    if (text[i] === '{') {
      let end = i + 1;
      let inPipe = false;
      while (end < len) {
        if (text[end] === '\\' && end + 1 < len) {
          end += 2;
          continue;
        }
        if (text[end] === '|') {
          inPipe = !inPipe;
        } else if (!inPipe && text[end] === '}') {
          break;
        }
        end += 1;
      }

      if (end < len && text[end] === '}') {
        flushPlain(i);
        pushToken(out, '{', baseOffset + i, 'brace');
        tokenizePlaceholderInner(text.slice(i + 1, end), baseOffset + i + 1, out);
        pushToken(out, '}', baseOffset + end, 'brace');
        i = end + 1;
        plainStart = i;
        continue;
      }
    }

    i += 1;
  }

  flushPlain(len);
}

function tokenizeQuotedPattern(text: string, baseOffset: number, out: ThemedToken[]) {
  const openIdx = text.indexOf('{{');
  const closeIdx = text.lastIndexOf('}}');
  if (openIdx !== -1 && closeIdx > openIdx + 1) {
    if (openIdx > 0) {
      pushToken(out, text.slice(0, openIdx), baseOffset, 'plain');
    }
    pushToken(out, '{{', baseOffset + openIdx, 'brace');
    tokenizePattern(text.slice(openIdx + 2, closeIdx), baseOffset + openIdx + 2, out);
    pushToken(out, '}}', baseOffset + closeIdx, 'brace');
    if (closeIdx + 2 < text.length) {
      pushToken(out, text.slice(closeIdx + 2), baseOffset + closeIdx + 2, 'plain');
    }
    return;
  }
  tokenizePattern(text, baseOffset, out);
}

function tokenizeDeclarationLine(line: string, lineOffset: number, out: ThemedToken[]) {
  const match = line.match(/^(\s*)(\.(?:input|local|match))(.*)$/);
  if (!match) {
    tokenizePattern(line, lineOffset, out);
    return;
  }
  const [, indent, keyword, rest] = match;
  pushToken(out, indent, lineOffset, 'plain');
  const kwStart = lineOffset + indent.length;
  pushToken(out, keyword, kwStart, 'keyword');

  let pos = indent.length + keyword.length;
  let i = 0;
  while (i < rest.length) {
    const ws = rest.slice(i).match(/^\s+/);
    if (ws) {
      pushToken(out, ws[0], lineOffset + pos + i, 'plain');
      i += ws[0].length;
      continue;
    }
    if (rest[i] === '$') {
      const varMatch = rest.slice(i).match(/^\$[A-Za-z_][A-Za-z0-9_.-]*/);
      if (varMatch) {
        pushToken(out, varMatch[0], lineOffset + pos + i, 'variable');
        i += varMatch[0].length;
        continue;
      }
    }
    if (rest[i] === '=') {
      pushToken(out, '=', lineOffset + pos + i, 'operator');
      i += 1;
      continue;
    }
    if (rest[i] === '{') {
      tokenizePattern(rest.slice(i), lineOffset + pos + i, out);
      break;
    }
    const word = rest.slice(i).match(/^[^\s]+/);
    if (word) {
      pushToken(out, word[0], lineOffset + pos + i, 'plain');
      i += word[0].length;
      continue;
    }
    pushToken(out, rest[i], lineOffset + pos + i, 'plain');
    i += 1;
  }
}

function tokenizeVariantLine(line: string, lineOffset: number, out: ThemedToken[]) {
  const openIdx = line.indexOf('{{');
  const prefix = line.slice(0, openIdx);
  let i = 0;
  while (i < prefix.length) {
    const ws = prefix.slice(i).match(/^\s+/);
    if (ws) {
      pushToken(out, ws[0], lineOffset + i, 'plain');
      i += ws[0].length;
      continue;
    }
    if (prefix[i] === '*') {
      pushToken(out, '*', lineOffset + i, 'keyword');
      i += 1;
      continue;
    }
    const token = prefix.slice(i).match(/^[^\s]+/);
    if (token) {
      const isNum = /^-?\d+(?:\.\d+)?$/.test(token[0]);
      pushToken(out, token[0], lineOffset + i, isNum ? 'number' : 'variant');
      i += token[0].length;
      continue;
    }
    i += 1;
  }
  tokenizeQuotedPattern(line.slice(openIdx), lineOffset + openIdx, out);
}

export function tokenizeMf2(source: string): ThemedToken[][] {
  const lines = source.split('\n');
  const result: ThemedToken[][] = [];
  let offset = 0;

  for (const line of lines) {
    const tokens: ThemedToken[] = [];

    if (line.length === 0) {
      result.push(tokens);
      offset += 1;
      continue;
    }

    // Comments at column 1: #, ##, ###
    if (/^#{1,3}(?:\s|$)/.test(line) || line.startsWith('#')) {
      pushToken(tokens, line, offset, 'comment');
      result.push(tokens);
      offset += line.length + 1;
      continue;
    }

    // Entry key at column 1: key = body
    const keyMatch = line.match(/^([A-Za-z_][A-Za-z0-9_.-]*)(\s*)(=)(\s*)(.*)$/);
    if (keyMatch && !keyMatch[1].endsWith('.')) {
      const [, key, wsBefore, eq, wsAfter, body] = keyMatch;
      let cursor = offset;
      pushToken(tokens, key, cursor, 'key');
      cursor += key.length;
      pushToken(tokens, wsBefore, cursor, 'plain');
      cursor += wsBefore.length;
      pushToken(tokens, eq, cursor, 'operator');
      cursor += eq.length;
      pushToken(tokens, wsAfter, cursor, 'plain');
      cursor += wsAfter.length;
      if (body.length > 0) {
        if (/^\.(?:input|local|match)\b/.test(body)) {
          tokenizeDeclarationLine(body, cursor, tokens);
        } else if (body.startsWith('{{')) {
          tokenizeQuotedPattern(body, cursor, tokens);
        } else {
          tokenizePattern(body, cursor, tokens);
        }
      }
      result.push(tokens);
      offset += line.length + 1;
      continue;
    }

    // Indented declaration (.input, .local, .match)
    if (/^\s+\.(?:input|local|match)\b/.test(line)) {
      tokenizeDeclarationLine(line, offset, tokens);
      result.push(tokens);
      offset += line.length + 1;
      continue;
    }

    // Indented quoted pattern ({{...}})
    if (/^\s+\{\{/.test(line)) {
      tokenizeQuotedPattern(line, offset, tokens);
      result.push(tokens);
      offset += line.length + 1;
      continue;
    }

    // Indented .match variant line (keys followed by {{...}})
    if (/^\s+[^\s{].*\{\{/.test(line)) {
      tokenizeVariantLine(line, offset, tokens);
      result.push(tokens);
      offset += line.length + 1;
      continue;
    }

    // Plain continuation line
    tokenizePattern(line, offset, tokens);
    result.push(tokens);
    offset += line.length + 1;
  }

  return result;
}

/**
 * Shiki-compatible transformer for Fumadocs that syntax-highlights `mf2`
 * (ICU MessageFormat v2) code blocks using GitHub Light and GitHub Dark colors.
 */
export function transformerMf2(): ShikiTransformer {
  return {
    name: 'polyglot-mf2',
    tokens() {
      const meta = (this.options.meta ?? {}) as Record<string, unknown>;
      if (meta._lang !== 'mf2') {
        return;
      }
      return tokenizeMf2(this.source);
    },
  };
}
