export function timecode(seconds: number) {
  const value = Math.max(0, Math.floor(seconds));
  return Math.floor(value / 60) + ':' + String(value % 60).padStart(2, '0');
}

// An elapsed playhead counts completed seconds. The round clock includes
// the current partial second so it only reaches zero at the actual deadline.
export function countdown(seconds: number) {
  return timecode(Math.ceil(seconds));
}
