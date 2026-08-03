interface StatusBarProps {
  status: string;
  busy: string | null;
}

export default function StatusBar({ status, busy }: StatusBarProps) {
  return <footer className="status">{busy ?? status}</footer>;
}
