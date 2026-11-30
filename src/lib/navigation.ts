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
