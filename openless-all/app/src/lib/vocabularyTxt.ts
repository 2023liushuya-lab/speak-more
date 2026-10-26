export const VOCAB_MAX_BYTES = 2 * 1024 * 1024;
export const VOCAB_MAX_ENTRIES = 10_000;
export function normalizeVocabularyPhrase(value: string): string {
  const phrase = value.trim().normalize('NFC');
  if (!phrase || Array.from(phrase).length > 100 || /[\p{Cc}\p{Cs}\u2028\u2029]/u.test(phrase)) {
    throw Error('词条须为 1–100 个 Unicode 字符，且不含控制字符');
  }
  return phrase;
}
export function decodeVocabularyTxt(bytes: Uint8Array): string {
  if (bytes.byteLength > VOCAB_MAX_BYTES) throw Error('文件超过 2 MB，未导入');
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    throw Error('文件必须使用 UTF-8 编码，未导入');
  }
}
export interface VocabularyPreview {
  phrases: string[];
  added: number;
  duplicate: number;
  invalid: number;
}
export function previewVocabularyTxt(text: string, existing: string[]): VocabularyPreview {
  if (new TextEncoder().encode(text).length > VOCAB_MAX_BYTES) throw Error('文件超过 2 MB，未导入');
  const known = new Set(existing.map((value) => value.trim().normalize('NFC')));
  const phrases: string[] = [];
  let duplicate = 0,
    invalid = 0;
  for (const line of text.replace(/^\uFEFF/, '').split(/\r\n|\n|\r/)) {
    if (!line.trim()) continue;
    let phrase: string;
    try {
      phrase = normalizeVocabularyPhrase(line);
    } catch {
      invalid++;
      continue;
    }
    if (known.has(phrase)) {
      duplicate++;
      continue;
    }
    known.add(phrase);
    phrases.push(phrase);
  }
  if (existing.length + phrases.length > VOCAB_MAX_ENTRIES)
    throw Error('合并后超过 10,000 条，未导入');
  return { phrases, added: phrases.length, duplicate, invalid };
}
export function vocabularyTxt(phrases: string[]): string {
  const lines = [...new Set(phrases.map(normalizeVocabularyPhrase))];
  return lines.length ? lines.join('\n') + '\n' : '';
}
