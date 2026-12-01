import i18n from "@/i18n";
import { commands, events } from "@/bindings";
import { notify } from "@/stores/noticeStore";

/**
 * Shows what Heed learned from the user's fixes after a paste, with an Undo
 * that takes the words and aliases back out of the Dictionary.
 */
export const listenForLearnedCorrections = () =>
  events.correctionsLearned.listen(({ payload: { learned } }) => {
    const [first] = learned;
    if (!first) return;
    const title =
      learned.length === 1
        ? i18n.t("dictionary.learned.toast", { word: first.written })
        : i18n.t("dictionary.learned.toastMany", { count: learned.length });
    const detail = learned
      .map(({ heard, written }) =>
        i18n.t("dictionary.learned.pair", { heard, written }),
      )
      .join(", ");
    notify({
      level: "info",
      title,
      detail,
      action: {
        label: i18n.t("common.undo"),
        onClick: () => void commands.forgetLearnedCorrections(learned),
      },
    });
  });
