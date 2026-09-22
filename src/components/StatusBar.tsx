interface StatusBarProps {
  status: string;
  busy: string | null;
}

export default function StatusBar({ status, busy }: StatusBarProps) {
  return (
    <footer className="status">
      {busy && <span className="spinner" aria-hidden="true" />}
      <span>{busy ?? status}</span>
    </footer>
  );
}
