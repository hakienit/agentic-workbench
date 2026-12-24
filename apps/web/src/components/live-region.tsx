// One persistent aria-live region in the layout (5A-58). Pages call announce(text) after a success.
import { createContext, useCallback, useContext, useState, type ReactNode } from "react";
import { useLocation } from "react-router";

type Announce = (text: string) => void;

const AnnounceContext = createContext<Announce>(() => {});

export function useAnnounce(): Announce {
  return useContext(AnnounceContext);
}

/** Renders the region (always mounted, even when empty) and provides announce() to its children. */
export function LiveRegion({ children }: { children: ReactNode }) {
  const { pathname } = useLocation();
  const [message, setMessage] = useState<{ text: string; path: string } | null>(null);
  const announce = useCallback<Announce>((text) => {
    setMessage({ text, path: window.location.pathname });
  }, []);
  // The text belongs to the page where it was announced; it is not carried to another page.
  const text = message !== null && message.path === pathname ? message.text : "";
  return (
    <AnnounceContext.Provider value={announce}>
      <div
        aria-live="polite"
        aria-atomic="true"
        className="min-h-6 text-sm text-success wrap-anywhere"
      >
        {text}
      </div>
      {children}
    </AnnounceContext.Provider>
  );
}
