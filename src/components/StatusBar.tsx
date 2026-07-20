interface StatusBarProps {
  status: string;
}

export default function StatusBar({ status }: StatusBarProps) {
  return <footer className="status">{status}</footer>;
}