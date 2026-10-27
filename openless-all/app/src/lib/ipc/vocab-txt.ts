import { invokeOrMock } from './shared';
import { mockVocab } from './mock-data';
import { previewVocabularyTxt } from '../vocabularyTxt';
export function chooseVocabularyTxt(): Promise<string | null> {
  return invokeOrMock('choose_vocab_txt', undefined, () => null);
}
export function importVocabularyTxt(
  text: string,
): Promise<{ added: number; duplicate: number; invalid: number }> {
  return invokeOrMock('import_vocab_txt', { text }, () => {
    const preview = previewVocabularyTxt(
      text,
      mockVocab.map((entry) => entry.phrase),
    );
    if (preview.invalid) throw Error('存在无效词条，未导入任何内容');
    const additions = preview.phrases.map((phrase) => ({
      id: crypto.randomUUID(),
      phrase,
      note: null,
      enabled: true,
      hits: 0,
      createdAt: new Date().toISOString(),
    }));
    mockVocab.unshift(...additions);
    return { added: preview.added, duplicate: preview.duplicate, invalid: 0 };
  });
}
export function exportVocabularyTxt(): Promise<boolean> {
  return invokeOrMock('export_vocab_txt', undefined, () => false);
}

export function exportVocabularyTemplate(): Promise<boolean> {
  return invokeOrMock('export_vocab_template', undefined, () => false);
}
