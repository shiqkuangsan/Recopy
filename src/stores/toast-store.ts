import { create } from "zustand";

const DURATION_MS = 2500;

interface ToastState {
  message: string;
  visible: boolean;
  show: (message: string) => void;
}

export const useToastStore = create<ToastState>((set) => {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return {
    message: "",
    visible: false,
    show: (message: string) => {
      clearTimeout(timer);
      set({ message, visible: true });
      timer = setTimeout(() => set({ visible: false }), DURATION_MS);
    },
  };
});
