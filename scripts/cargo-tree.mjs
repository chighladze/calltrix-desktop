// CI can force ANSI styling on Cargo's repeated-dependency marker even in a pipe.
export function cargoTreeArgs(...args) {
  return ['tree', '--color', 'never', ...args];
}
