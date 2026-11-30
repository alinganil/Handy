import type { TFunction } from "i18next";
import type { ModelInfo } from "@/bindings";
import { formatModelSize } from "@/lib/utils/format";
import { languageList, languageName } from "@/lib/constants/languages";

/** Speed and accuracy as words. Scores are 0–1 from the catalog benchmarks. */
export const modelHint = (model: ModelInfo, t: TFunction): string | null => {
  // 0 accuracy means the catalog has no measurement for it.
  if (model.accuracy_score <= 0) return null;
  const speed =
    model.speed_score >= 0.85
      ? t("modelSelector.hint.fast")
      : model.speed_score >= 0.5
        ? t("modelSelector.hint.balanced")
        : t("modelSelector.hint.slower");
  const accuracy =
    model.accuracy_score >= 0.75
      ? t("modelSelector.hint.veryAccurate")
      : model.accuracy_score >= 0.65
        ? t("modelSelector.hint.accurate")
        : t("modelSelector.hint.lessAccurate");
  return `${speed} · ${accuracy}`;
};

/** "English", "English and German", or "99 languages". */
export const modelLanguages = (
  model: ModelInfo,
  t: TFunction,
  uiLanguage: string,
): string | null => {
  // Region variants (en-US, en-GB) count as one language.
  const bases = [
    ...new Set(model.supported_languages.map((l) => l.split(/[-_]/)[0])),
  ];
  if (bases.length === 0) return null;
  if (bases.length === 1) return languageName(bases[0], uiLanguage);
  if (bases.length <= 3) return languageList(bases, uiLanguage);
  return t("modelSelector.languageCount", { n: bases.length });
};

/** The meta line under a model's name: size, hint and languages. */
export const modelMeta = (
  model: ModelInfo,
  t: TFunction,
  uiLanguage: string,
): string =>
  [
    model.size_mb > 0 ? formatModelSize(model.size_mb) : null,
    modelHint(model, t),
    modelLanguages(model, t, uiLanguage),
  ]
    .filter(Boolean)
    .join(" · ");
