import type { Component, HermesStatus, StackStatus } from "./api";

export interface AttentionItem {
  key: string;
  label: string;
  detail: string;
  pillar?: string;
  fix: string;
}

/**
 * The exact list behind the top-bar attention count. StatusBar shows its length and
 * Diagnostics renders the same items, so the chip and its destination can never disagree.
 */
export function attentionItems(stack: StackStatus | null, hermes: HermesStatus | null): AttentionItem[] {
  const items: AttentionItem[] = [];
  const failing: Component[] = stack ? stack.components.filter((c) => !c.ok && !c.optional) : [];
  for (const c of failing) {
    items.push({
      key: c.id,
      label: c.label,
      detail: c.detail,
      pillar: stack?.pillars.find((p) => p.number === c.pillar)?.title,
      fix: "setup",
    });
  }
  const hermesOk = Boolean(hermes?.installed && hermes.config_ok);
  if (hermes && !hermesOk && !failing.some((c) => c.id === "hermes" || c.id === "hermes-model")) {
    items.push({
      key: "hermes-config",
      label: "Hermes configuration",
      detail: hermes.error ?? (hermes.installed ? "Hermes config could not be read" : "Hermes is not installed"),
      pillar: "Hermes Agent Engine",
      fix: "setup",
    });
  }
  return items;
}
