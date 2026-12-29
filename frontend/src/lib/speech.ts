/** Model and language choices for speech services (`connections.rs` `Connection`). */

/** Suggested model names (the self-hosted speech service's `GET /v1/models`); any other name can be typed. */
export const SPEECH_MODELS = [
  'faster-whisper-large-v3',
  'faster-whisper-medium',
  'faster-whisper-small',
  'faster-whisper-tiny.en',
  'parakeet',
  'whisper-1',
]

const LANGUAGES: [string, string][] = [
  ['en', 'English'],
  ['', 'Auto-detect'],
  ['hi', 'Hindi'],
  ['te', 'Telugu'],
  ['ta', 'Tamil'],
  ['kn', 'Kannada'],
  ['de', 'German'],
  ['fr', 'French'],
  ['es', 'Spanish'],
]

/** [code, name] options for the Language picker; a code set in config.toml but not listed is kept. */
export function speechLanguages(current: string): [string, string][] {
  return LANGUAGES.some(([c]) => c === current) ? LANGUAGES : [...LANGUAGES, [current, current]]
}
