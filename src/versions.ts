export function isNewerVersion(candidate: string, installed: string): boolean {
  const parts = (value: string) =>
    value.split(/[.+-]/).map((piece) => {
      const number = Number.parseInt(piece, 10);
      return Number.isFinite(number) ? number : 0;
    });
  const next = parts(candidate);
  const current = parts(installed);
  for (let index = 0; index < Math.max(next.length, current.length); index += 1) {
    const left = next[index] ?? 0;
    const right = current[index] ?? 0;
    if (left !== right) return left > right;
  }
  return false;
}
