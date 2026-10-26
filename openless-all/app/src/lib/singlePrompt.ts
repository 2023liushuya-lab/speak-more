import type { StylePack } from './types';
export interface PromptStore {
  save(
    id: string,
    prompt: string,
    expectedPrompt: string,
    expectedUpdatedAt: string | null,
  ): Promise<StylePack>;
  list(): Promise<StylePack[]>;
}
export async function persistSinglePrompt(
  baseline: StylePack | null,
  prompt: string,
  store: PromptStore,
) {
  if (!prompt.trim()) throw Error('Prompt 不能为空');
  if (!baseline) throw Error('未找到可编辑的 Prompt，请重新载入；当前文字已保留。');
  // The Core compares and updates under its repository lock; no full-pack write or activation.
  const pack = await store.save(baseline.id, prompt, baseline.prompt, baseline.updatedAt ?? null);
  try {
    const active = (await store.list()).find((item) => item.active);
    return { pack, active: active?.id === pack.id };
  } catch {
    // Do not turn a successful persistence into a false save failure and automatic resubmission.
    return { pack, active: null };
  }
}
