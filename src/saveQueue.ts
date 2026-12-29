import type { App } from "./api";

/** One writer for all editors. Keep failed drafts for retry and never replace a newer edit. */
export function saveQueue(save: (app: App) => Promise<void>) {
  const drafts = new Map<string, App>();
  let writing: Promise<void> | undefined;
  async function drain() {
    while (drafts.size) {
      const app = drafts.values().next().value!;
      await save(app);
      if (drafts.get(app.id) === app) drafts.delete(app.id);
    }
  }
  return {
    edit(app: App) {
      drafts.set(app.id, app);
    },
    current(app: App) {
      return drafts.get(app.id) ?? app;
    },
    async flush() {
      while (drafts.size || writing) {
        writing ??= drain().finally(() => {
          writing = undefined;
        });
        await writing;
      }
    },
  };
}
