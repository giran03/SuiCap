// Live per-track audio preview (ported from Clipper's previewAudio.ts). Every audio stream of the
// source plays as its own element, kept in step with the <video>, through a gain node per track so
// the inspector's mute and volume are heard immediately, and an analyser per track for the meters.
// The video's own audio is muted while this runs.
import { meterLevel, needsResync } from "./audioMix";

export type PreviewTrackSource = { position: number; url: string };

type Voice = { position: number; el: HTMLAudioElement; gain: GainNode; level: number; analyser: AnalyserNode; buf: Float32Array<ArrayBuffer> };

const GAIN_SMOOTHING_SECONDS = 0.015;
const VIDEO_EVENTS = ["play", "pause", "seeking", "seeked", "ratechange", "timeupdate"] as const;

export class PreviewAudio {
  #ctx = new AudioContext();
  #voices: Voice[] = [];
  #video: HTMLVideoElement;
  #videoWasMuted: boolean;
  #onEvent = (e: Event) => this.#handle(e.type);

  constructor(video: HTMLVideoElement, tracks: PreviewTrackSource[]) {
    this.#video = video;
    this.#videoWasMuted = video.muted;
    const master = this.#ctx.createGain();
    master.connect(this.#ctx.destination);

    for (const t of tracks) {
      const el = new Audio();
      el.crossOrigin = "anonymous"; // required so the Web Audio graph is allowed to read the samples
      el.preload = "auto";
      el.src = t.url;
      const gain = this.#ctx.createGain();
      const analyser = this.#ctx.createAnalyser();
      analyser.fftSize = 1024;
      this.#ctx.createMediaElementSource(el).connect(gain);
      gain.connect(master);
      gain.connect(analyser); // a side branch only the meter listens to
      this.#voices.push({ position: t.position, el, gain, level: -1, analyser, buf: new Float32Array(analyser.fftSize) });
    }

    video.muted = true;
    for (const name of VIDEO_EVENTS) video.addEventListener(name, this.#onEvent);
    this.#syncRate();
    this.#syncTime(true);
    if (!video.paused) this.#play();
  }

  #handle(type: string) {
    if (type === "play") this.#play();
    else if (type === "pause") this.#pause();
    else if (type === "ratechange") this.#syncRate();
    // While paused nothing is heard, so scrubbing does not seek every track: play() lines them up.
    else if (this.#video.paused) return;
    else if (type === "seeking" || type === "seeked") this.#syncTime(true);
    else this.#syncTime(false); // timeupdate: only correct real drift
  }

  #play() {
    void this.#ctx.resume();
    this.#syncRate();
    this.#syncTime(true);
    for (const v of this.#voices) void v.el.play().catch(() => {});
  }

  #pause() {
    for (const v of this.#voices) v.el.pause();
  }

  #syncRate() {
    for (const v of this.#voices) v.el.playbackRate = this.#video.playbackRate;
  }

  #syncTime(force: boolean) {
    const t = this.#video.currentTime;
    for (const v of this.#voices) {
      if (force || needsResync(v.el.currentTime, t)) v.el.currentTime = t;
    }
  }

  /** Applies each track's linear gain. Cheap enough to call on every video frame. */
  update(gainOf: (position: number) => number) {
    const now = this.#ctx.currentTime;
    for (const v of this.#voices) {
      const level = gainOf(v.position);
      if (level === v.level) continue;
      v.level = level;
      v.gain.gain.setTargetAtTime(level, now, GAIN_SMOOTHING_SECONDS);
    }
  }

  /** Meter position 0..1 per audio position, after mute and volume. */
  levels(): Map<number, number> {
    const out = new Map<number, number>();
    for (const v of this.#voices) {
      v.analyser.getFloatTimeDomainData(v.buf);
      let sum = 0;
      for (let i = 0; i < v.buf.length; i++) sum += v.buf[i] * v.buf[i];
      out.set(v.position, meterLevel(Math.sqrt(sum / v.buf.length)));
    }
    return out;
  }

  dispose() {
    for (const name of VIDEO_EVENTS) this.#video.removeEventListener(name, this.#onEvent);
    for (const v of this.#voices) {
      v.el.pause();
      v.el.removeAttribute("src");
      v.el.load();
    }
    void this.#ctx.close();
    this.#video.muted = this.#videoWasMuted;
  }
}
