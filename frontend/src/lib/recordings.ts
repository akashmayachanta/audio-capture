// Recordings from audcap.exe joined with transcription jobs from the transcriber.

/** `GET /api/recordings` item (backend/recorder/src/web_api/files.rs `RecordingJson`). */
export type LocalRecording = {
  id: string
  file: string
  started: string
  started_iso: string
  duration_secs: number | null
  apps: string[]
  trigger: 'auto' | 'manual' | null
  status: string
  speakers: string[]
  transcribed: boolean
  /** Changes when the transcript is redone. */
  transcript_mtime: number | null
}

export type Job = {
  id: number
  rec_id: string
  state: 'queued' | 'running' | 'done' | 'error' | 'cancelled'
  phase: string
  progress: number
  error: string
  created: number
  /** `api` = a speech-API job (run by the tray); absent = the local transcriber's. */
  source?: 'api'
}

export type Row = LocalRecording & { job: Job | null }

export function mergeRecordings(local: LocalRecording[], jobs: Job[]): Row[] {
  const latest = new Map<string, Job>()
  for (const j of jobs) {
    const prev = latest.get(j.rec_id)
    if (!prev || j.created >= prev.created) latest.set(j.rec_id, j)
  }
  return local.map((r) => ({ ...r, job: latest.get(r.id) ?? null }))
}

/** Same Windows folder: case-insensitive, either slash, trailing slash ignored. */
export function sameFolder(a: string, b: string): boolean {
  const norm = (p: string) => p.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase()
  return norm(a) === norm(b)
}

export const isBusy = (r: Row): boolean => r.job?.state === 'queued' || r.job?.state === 'running'

/** What the button in the player does for this recording. */
export const playerAction = (r: Row): 'transcribe' | 'cancel' | 'redo' => (isBusy(r) ? 'cancel' : r.transcribed ? 'redo' : 'transcribe')

export const progressLabel = (j: Job): string => (j.state === 'queued' ? 'Queued' : `${Math.round(j.progress * 100)}%`)

/** The line beside the date: only what is unusual about the recording. */
export function note(r: LocalRecording): string {
  const apps = r.apps.join(', ')
  const how = r.trigger === 'auto' ? `Recorded automatically${apps && ` from ${apps}`}` : apps && `With ${apps}`
  return [how, r.status === 'recovered' && 'Recovered after a crash'].filter(Boolean).join(' · ')
}

/** Why Transcribe can't be used now (null = it can). `uses` is null until the config is read. */
export function transcribeProblem(s: {
  uses: 'local' | 'api' | null
  online: boolean
  folderMismatch: boolean
  modelReady: boolean
  serviceProblem: string
}): 'loading' | 'service' | 'offline' | 'folder' | 'model' | null {
  if (s.uses === null) return 'loading'
  if (s.uses === 'api') return s.serviceProblem ? 'service' : null
  if (!s.online) return 'offline'
  if (s.folderMismatch) return 'folder'
  return s.modelReady ? null : 'model'
}
