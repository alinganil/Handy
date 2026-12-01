// Lets a page open another sidebar section, or a meeting, without threading
// props through every section component. App listens and switches.

const EVENT = "heed:navigate";
const OPEN_MEETING = "heed:open-meeting";

/** A meeting to open once the Meetings page mounts. */
let pendingMeeting: number | null = null;

export const navigateTo = (section: string) =>
  window.dispatchEvent(new CustomEvent<string>(EVENT, { detail: section }));

export const onNavigate = (handler: (section: string) => void) => {
  const listener = (event: Event) =>
    handler((event as CustomEvent<string>).detail);
  window.addEventListener(EVENT, listener);
  return () => window.removeEventListener(EVENT, listener);
};

export const openMeeting = (id: number) => {
  pendingMeeting = id;
  navigateTo("meetings");
  window.dispatchEvent(new CustomEvent<number>(OPEN_MEETING, { detail: id }));
};

/** The meeting asked for before the Meetings page was showing, once. */
export const takePendingMeeting = () => {
  const id = pendingMeeting;
  pendingMeeting = null;
  return id;
};

const COMMAND_PALETTE = "heed:command-palette";

/** Opens the ⌘K palette from anywhere, such as the sidebar's search row. */
export const openCommandPalette = () =>
  window.dispatchEvent(new Event(COMMAND_PALETTE));

export const onOpenCommandPalette = (handler: () => void) => {
  window.addEventListener(COMMAND_PALETTE, handler);
  return () => window.removeEventListener(COMMAND_PALETTE, handler);
};

export const onOpenMeeting = (handler: (id: number) => void) => {
  const listener = (event: Event) => {
    pendingMeeting = null;
    handler((event as CustomEvent<number>).detail);
  };
  window.addEventListener(OPEN_MEETING, listener);
  return () => window.removeEventListener(OPEN_MEETING, listener);
};

const ASK_BAR = "heed:ask-bar";

/** Opens the ⌘J Ask Heed bar, optionally with a question typed in. */
export const openAskBar = (question?: string) =>
  window.dispatchEvent(
    new CustomEvent<string | undefined>(ASK_BAR, { detail: question }),
  );

export const onOpenAskBar = (handler: (question?: string) => void) => {
  const listener = (event: Event) =>
    handler((event as CustomEvent<string | undefined>).detail);
  window.addEventListener(ASK_BAR, listener);
  return () => window.removeEventListener(ASK_BAR, listener);
};

/** A place in a meeting's transcript a citation points at. */
export interface TranscriptFocus {
  meetingId: number;
  /** Seconds from the start, when known. */
  startSecs: number | null;
  /** Words from the passage, to find it in the transcript text. */
  snippet: string;
}

const FOCUS_TRANSCRIPT = "heed:focus-transcript";
let pendingFocus: TranscriptFocus | null = null;

/** Opens a meeting at a cited passage. The meeting view takes the focus
 * with `takeTranscriptFocus` when it mounts, or hears `onFocusTranscript`
 * when it's already open. */
export const openMeetingAt = (focus: TranscriptFocus) => {
  pendingFocus = focus;
  openMeeting(focus.meetingId);
  window.dispatchEvent(
    new CustomEvent<TranscriptFocus>(FOCUS_TRANSCRIPT, { detail: focus }),
  );
};

/** The passage asked for before the meeting was showing, once. */
export const takeTranscriptFocus = (meetingId: number) => {
  if (pendingFocus?.meetingId !== meetingId) return null;
  const focus = pendingFocus;
  pendingFocus = null;
  return focus;
};

export const onFocusTranscript = (
  handler: (focus: TranscriptFocus) => void,
) => {
  const listener = (event: Event) => {
    pendingFocus = null;
    handler((event as CustomEvent<TranscriptFocus>).detail);
  };
  window.addEventListener(FOCUS_TRANSCRIPT, listener);
  return () => window.removeEventListener(FOCUS_TRANSCRIPT, listener);
};
