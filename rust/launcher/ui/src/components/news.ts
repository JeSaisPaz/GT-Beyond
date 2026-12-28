// What an update did, in sentences: the home screen's ticker and the Workshop say the same.

import { t, type Lang } from "../i18n.js";
import type { UpdateReport } from "../ipc.js";

export function updateNews(lang: Lang, update: UpdateReport): string[] {
  const news: string[] = [];
  const names = (mods: [string, unknown][]) => ({ names: mods.map(([id]) => id).join(", ") });
  if (update.updated.length) news.push(t(lang, "play.updated", { names: update.updated.join(", ") }));
  if (update.pulled?.length) news.push(t(lang, "play.pulled", { names: update.pulled.join(", ") }));
  if (update.unsigned?.length) news.push(t(lang, "play.unsigned", { names: update.unsigned.join(", ") }));
  if (update.kept_old.length) news.push(t(lang, "play.keptOld", names(update.kept_old)));
  if (update.failed.length) news.push(t(lang, "play.updateFailed", names(update.failed)));
  return news;
}
