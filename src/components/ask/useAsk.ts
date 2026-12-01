import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type AskCitation,
  type AskProviderStatus,
  type AskTurn,
} from "@/bindings";
import { useSettings } from "@/hooks/useSettings";

/** One question in the panel and what came back. */
export interface AskExchange {
  requestId: string;
  question: string;
  /** Grows while the answer streams in. */
  answer: string;
  citations: AskCitation[];
  status: "asking" | "done" | "error" | "cancelled";
  /** False when nothing in the meetings matched the question. */
  found: boolean;
  /** An error code from `ask_question`, or the provider's message. */
  error?: string;
}

const newRequestId = () =>
  typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `${Date.now()}-${Math.random().toString(36).slice(2)}`;

/** Who answers, kept in step with the post-processing settings. */
export const useAskProvider = () => {
  const { settings } = useSettings();
  const [status, setStatus] = useState<AskProviderStatus | null>(null);

  const refresh = useCallback(async () => {
    setStatus(await commands.getAskProvider());
  }, []);

  // The settings object changes whenever a provider, model or key does.
  useEffect(() => {
    refresh();
  }, [refresh, settings]);

  return { status, refresh };
};

/** A conversation with Ask Heed about one meeting, or all of them. Earlier
 * turns go along with each question so follow-ups make sense. */
export const useAsk = (meetingId: number | null) => {
  const [exchanges, setExchanges] = useState<AskExchange[]>([]);
  const exchangesRef = useRef(exchanges);
  exchangesRef.current = exchanges;

  const update = useCallback(
    (requestId: string, change: (e: AskExchange) => AskExchange) =>
      setExchanges((all) =>
        all.map((e) => (e.requestId === requestId ? change(e) : e)),
      ),
    [],
  );

  useEffect(() => {
    const unlisten = events.askToken.listen(({ payload }) =>
      update(payload.request_id, (e) =>
        e.status === "asking" ? { ...e, answer: e.answer + payload.delta } : e,
      ),
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [update]);

  // A new scope is a new conversation.
  useEffect(() => setExchanges([]), [meetingId]);

  const asking = exchanges.some((e) => e.status === "asking");

  const ask = useCallback(
    async (question: string) => {
      const text = question.trim();
      if (!text || exchangesRef.current.some((e) => e.status === "asking"))
        return;
      const history: AskTurn[] = exchangesRef.current
        .filter((e) => e.status === "done" && e.found)
        .map((e) => ({ question: e.question, answer: e.answer }));
      const requestId = newRequestId();
      setExchanges((all) => [
        ...all,
        {
          requestId,
          question: text,
          answer: "",
          citations: [],
          status: "asking",
          found: true,
        },
      ]);
      const result = await commands.askQuestion(
        text,
        { meeting_id: meetingId },
        history,
        requestId,
      );
      update(requestId, (e) => {
        if (e.status === "cancelled") return e;
        if (result.status === "error") {
          return result.error === "cancelled"
            ? { ...e, status: "cancelled" }
            : { ...e, status: "error", error: result.error };
        }
        return {
          ...e,
          status: "done",
          answer: result.data.answer,
          citations: result.data.citations,
          found: result.data.found,
        };
      });
    },
    [meetingId, update],
  );

  const cancel = useCallback(() => {
    const current = exchangesRef.current.find((e) => e.status === "asking");
    if (!current) return;
    update(current.requestId, (e) => ({ ...e, status: "cancelled" }));
    commands.cancelAsk(current.requestId);
  }, [update]);

  const reset = useCallback(() => {
    cancel();
    setExchanges([]);
  }, [cancel]);

  return { exchanges, asking, ask, cancel, reset };
};
