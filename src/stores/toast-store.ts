import { create } from "zustand";

const DURATION_MS = 2500;
/** Time to read the message and reach the button. */
const ACTION_DURATION_MS = 10000;

interface ToastAction {
  label: string;
  run: () => void;
}

interface ToastState {
  message: string;
  action?: ToastAction;
  visible: boolean;
  show: (message: string, action?: ToastAction) => void;
  hide: () => void;
}

export const useToastStore = create<ToastState>((set) => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const hide = () => {
    clearTimeout(timer);
    set({ visible: false });
  };
  return {
    message: "",
    visible: false,
    show: (message, action) => {
      clearTimeout(timer);
      set({ message, action, visible: true });
      timer = setTimeout(hide, action ? ACTION_DURATION_MS : DURATION_MS);
    },
    hide,
  };
});
