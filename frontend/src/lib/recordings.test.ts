import { describe, expect, it } from 'vitest'
import { mergeRecordings, note, playerAction, progressLabel, transcribeProblem, type Job, type LocalRecording } from './recordings'

const rec = (id: string): LocalRecording => ({
  id,
  file: id.split('/').pop()!,
  started: '2026-11-16 11:52',
  started_iso: '2026-11-16T11:52:00+05:30',
  duration_secs: 60,
  apps: ['Teams'],
  trigger: 'auto',
  status: 'complete',
  speakers: ['me', 'others'],
  transcribed: false,
  transcript_mtime: null,
})

const job = (id: number, rec_id: string, created: number, state: Job['state'] = 'done'): Job => ({
  id,
  rec_id,
  state,
  phase: '',
  progress: 0,
  error: '',
  created,
})

describe('mergeRecordings', () => {
  it('attaches the newest job per recording', () => {
    const rows = mergeRecordings([rec('a.opus'), rec('b.opus')], [job(1, 'a.opus', 10, 'error'), job(2, 'a.opus', 20, 'running')])
    expect(rows[0].job!.id).toBe(2)
    expect(rows[1].job).toBeNull()
    expect(rows.map((r) => r.id)).toEqual(['a.opus', 'b.opus'])
  })
})

describe('playerAction', () => {
  const row = (transcribed: boolean, state?: Job['state']) => ({ ...rec('a.opus'), transcribed, job: state ? job(1, 'a.opus', 1, state) : null })
  it('is Transcribe, then Cancel while it runs, then Redo', () => {
    expect(playerAction(row(false))).toBe('transcribe')
    expect(playerAction(row(false, 'queued'))).toBe('cancel')
    expect(playerAction(row(true, 'running'))).toBe('cancel')
    expect(playerAction(row(true, 'done'))).toBe('redo')
    expect(playerAction(row(false, 'error'))).toBe('transcribe')
  })
})

describe('progressLabel', () => {
  it('is a percentage once the job runs', () => {
    expect(progressLabel({ ...job(1, 'a', 1, 'queued') })).toBe('Queued')
    expect(progressLabel({ ...job(1, 'a', 1, 'running'), progress: 0.044 })).toBe('4%')
  })
})

describe('note', () => {
  it('only says what is unusual', () => {
    expect(note({ ...rec('a'), trigger: 'manual', apps: [] })).toBe('')
    expect(note(rec('a'))).toBe('Recorded automatically from Teams')
    expect(note({ ...rec('a'), apps: [] })).toBe('Recorded automatically')
    expect(note({ ...rec('a'), trigger: 'manual', status: 'recovered' })).toBe('With Teams · Recovered after a crash')
  })
})

describe('transcribeProblem', () => {
  it('waits for the settings, then only a service can be in the way', () => {
    expect(transcribeProblem({ uses: null, serviceProblem: '' })).toBe('loading')
    expect(transcribeProblem({ uses: 'local', serviceProblem: '' })).toBeNull()
    expect(transcribeProblem({ uses: 'api', serviceProblem: '' })).toBeNull()
    expect(transcribeProblem({ uses: 'api', serviceProblem: 'No model' })).toBe('service')
  })
})
