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

export type PromptLeaveChoice = 'save' | 'discard' | 'stay';
export function createPromptLeaveGuard(actions: {
  hasChanges(): boolean;
  isBusy(): boolean;
  show(visible: boolean): void;
  save(): Promise<boolean>;
  discard(): void;
}) {
  let pending: { promise: Promise<boolean>; resolve(value: boolean): void } | null = null;
  let choosing = false;
  const settle = (value: boolean) => {
    const current = pending;
    pending = null;
    actions.show(false);
    current?.resolve(value);
  };
  return {
    requestLeave(): Promise<boolean> {
      if (pending) return pending.promise;
      if (actions.isBusy()) return Promise.resolve(false);
      if (!actions.hasChanges()) return Promise.resolve(true);
      let resolve!: (value: boolean) => void;
      const promise = new Promise<boolean>((yes) => {
        resolve = yes;
      });
      pending = { promise, resolve };
      actions.show(true);
      return promise;
    },
    async choose(choice: PromptLeaveChoice) {
      if (!pending || choosing) return;
      choosing = true;
      try {
        if (choice === 'stay') settle(false);
        else if (choice === 'discard') {
          actions.discard();
          settle(true);
        } else settle(await actions.save());
      } catch {
        settle(false);
      } finally {
        choosing = false;
      }
    },
    dispose() {
      settle(false);
    },
  };
}

export interface PromptComparison {
  saved: StylePack;
  draft: string;
}
export function isVoicePromptConflict(error: unknown): boolean {
  if (typeof error === 'object' && error !== null && 'details' in error) {
    const details = error.details;
    if (typeof details === 'object' && details !== null && 'reason' in details)
      return details.reason === 'voice_prompt_conflict';
  }
  return typeof error === 'string' && error.includes('Voice prompt changed');
}
export async function compareCurrentPrompt(
  baseline: StylePack,
  draft: string,
  store: Pick<PromptStore, 'list'>,
): Promise<PromptComparison> {
  const saved = (await store.list()).find((item) => item.id === baseline.id);
  if (!saved) throw Error('原 Prompt 已不存在；你的草稿仍保留，请复制后处理。');
  return { saved: { ...saved }, draft };
}
export function persistComparedPrompt(comparison: PromptComparison, store: PromptStore) {
  // Reuse the same CAS gate. A second remote change must require another comparison.
  return persistSinglePrompt(comparison.saved, comparison.draft, store);
}
