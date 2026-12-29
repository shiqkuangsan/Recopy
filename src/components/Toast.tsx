import { useToastStore } from "../stores/toast-store";

/** Short message over the main panel, for actions that failed without closing it. */
export function Toast() {
  const message = useToastStore((s) => s.message);
  const visible = useToastStore((s) => s.visible);

  return (
    <div
      role="status"
      className="pointer-events-none absolute inset-x-0 bottom-5 z-50 flex justify-center px-4"
    >
      {visible && (
        <div className="animate-in fade-in-0 slide-in-from-bottom-2 max-w-full rounded-lg border border-border bg-popover px-3 py-2 text-sm text-popover-foreground shadow-lg">
          {message}
        </div>
      )}
    </div>
  );
}
