import { useToastStore } from "../stores/toast-store";

/** Short message over the main panel, for actions that failed without closing it. */
export function Toast() {
  const message = useToastStore((s) => s.message);
  const action = useToastStore((s) => s.action);
  const visible = useToastStore((s) => s.visible);
  const hide = useToastStore((s) => s.hide);

  return (
    <div
      role="status"
      className="pointer-events-none absolute inset-x-0 bottom-5 z-50 flex justify-center px-4"
    >
      {visible && (
        <div className="animate-in fade-in-0 slide-in-from-bottom-2 flex max-w-full items-center gap-3 rounded-lg border border-border bg-popover px-3 py-2 text-sm text-popover-foreground shadow-lg">
          <span>{message}</span>
          {action && (
            <button
              type="button"
              data-toast-action
              onClick={() => {
                hide();
                action.run();
              }}
              className="pointer-events-auto shrink-0 cursor-pointer rounded-sm font-medium text-primary outline-none transition-opacity hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
            >
              {action.label}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
