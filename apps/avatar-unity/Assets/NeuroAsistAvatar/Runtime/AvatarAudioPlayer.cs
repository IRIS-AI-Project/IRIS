using System;
using System.Collections;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Networking;

namespace NeuroAsist.Avatar
{
    public sealed class AvatarAudioPlayer : MonoBehaviour
    {
        private sealed class QueuedClip
        {
            public AudioClip Clip;
            public int Sequence;
            public AudioSource Source;
            public double Start;
            public double End;
            public bool Started;
        }

        private const double ScheduleLeadSeconds = .04;
        [SerializeField] private AvatarRuntimeSettings settings;
        [SerializeField] private AudioSource audioSource;
        private readonly Queue<QueuedClip> queued = new Queue<QueuedClip>();
        private readonly Queue<QueuedClip> scheduled = new Queue<QueuedClip>(2);
        private AudioSource secondSource;
        private global::uLipSync.uLipSync secondLipSync;
        private AudioSource currentStreamSource;
        private int generation;
        private AudioClip runtimeClip;
        private Coroutine playback;
        private bool streamEnded;
        private bool streamStarted;
        private Action onStreamStarted;
        private Action onStreamFinished;
        private Action<string> onStreamFailed;

        public AudioSource Source => currentStreamSource != null ? currentStreamSource : audioSource;
        public int Generation => generation;
        public bool IsPlaying => (audioSource != null && audioSource.isPlaying) || playback != null;
        public event Action<int> StreamClipStarted;
        public event Action<int> StreamClipFinished;
        public void Configure(AvatarRuntimeSettings value, AudioSource source) { settings = value; audioSource = source; }
        // The WebView can target a concrete Windows output device. Keep Unity
        // playing silently in that mode so its lip-sync remains driven by the
        // same clip without producing a second audible copy of the voice.
        public void SetMuted(bool muted)
        {
            if (audioSource != null) audioSource.mute = muted;
            if (secondSource != null) secondSource.mute = muted;
            if (secondLipSync != null) secondLipSync.enabled = !muted;
        }

        public void Play(string audioUrl, int token, Action onStarted, Action onFinished, Action<string> onFailed)
        {
            Stop(); generation = token; StartCoroutine(DownloadAndPlay(audioUrl, token, onStarted, onFinished, onFailed));
        }

        public void BeginStream(int token, Action onStarted, Action onFinished, Action<string> onFailed)
        {
            Stop(); generation = token; streamEnded = false; streamStarted = false;
            onStreamStarted = onStarted; onStreamFinished = onFinished; onStreamFailed = onFailed;
        }

        public void EnqueueWav(byte[] wav, int token, int sequence = 0)
        {
            if (token != generation) return;
            try
            {
                queued.Enqueue(new QueuedClip { Clip = WavClipDecoder.Decode(wav, "avatar-stream-" + token), Sequence = sequence });
                if (playback == null) playback = StartCoroutine(PlayStream(token));
            }
            catch (Exception ex) { onStreamFailed?.Invoke(ex.Message); Stop(); }
        }

        public void EndStream(int token)
        {
            if (token != generation) return;
            streamEnded = true;
            if (playback == null && queued.Count == 0) FinishStream(token);
        }

        public void Stop()
        {
            generation++;
            if (playback != null) { StopCoroutine(playback); playback = null; }
            if (audioSource != null) { audioSource.Stop(); audioSource.clip = null; }
            if (secondSource != null) { secondSource.Stop(); secondSource.clip = null; }
            currentStreamSource = null;
            if (runtimeClip != null) { Destroy(runtimeClip); runtimeClip = null; }
            while (scheduled.Count > 0) Destroy(scheduled.Dequeue().Clip);
            while (queued.Count > 0) { var item = queued.Dequeue(); if (item.Clip != null) Destroy(item.Clip); }
            streamEnded = false; streamStarted = false;
            onStreamStarted = null; onStreamFinished = null; onStreamFailed = null;
        }

        private AudioSource GetSecondSource()
        {
            if (secondSource == null)
            {
                var nextAudio = new GameObject("Scheduled speech");
                nextAudio.SetActive(false);
                nextAudio.transform.SetParent(audioSource.transform, false);
                secondSource = nextAudio.AddComponent<AudioSource>();
                secondSource.playOnAwake = false;
                // An audio filter belongs to one source. The second source
                // needs its own analyser and shares the same avatar expressions.
                var firstLipSync = audioSource.GetComponent<global::uLipSync.uLipSync>();
                var bridge = audioSource.GetComponent<Vrm10PhonemeLipSync>();
                if (firstLipSync != null && bridge != null &&
                    settings.LipSyncMode != LipSyncMode.Disabled && settings.LipSyncMode != LipSyncMode.VolumeFallback)
                {
                    secondLipSync = nextAudio.AddComponent<global::uLipSync.uLipSync>();
                    secondLipSync.profile = firstLipSync.profile;
                    secondLipSync.outputSoundGain = firstLipSync.outputSoundGain;
                    secondLipSync.enabled = !audioSource.mute;
                    secondLipSync.onLipSyncUpdate.AddListener(info => bridge.OnSourceLipSyncUpdate(secondSource, info));
                }
                nextAudio.SetActive(true);
            }
            secondSource.outputAudioMixerGroup = audioSource.outputAudioMixerGroup;
            secondSource.spatialBlend = audioSource.spatialBlend;
            secondSource.panStereo = audioSource.panStereo;
            secondSource.pitch = audioSource.pitch;
            secondSource.priority = audioSource.priority;
            secondSource.ignoreListenerPause = audioSource.ignoreListenerPause;
            secondSource.mute = audioSource.mute;
            return secondSource;
        }

        private IEnumerator PlayStream(int token)
        {
            double prebuffer = streamStarted ? 0 : settings.StreamPlaybackPrebufferSeconds;
            double nextStart = AudioSettings.dspTime + Math.Max(ScheduleLeadSeconds, prebuffer);
            while (token == generation)
            {
                double now = AudioSettings.dspTime;
                while (scheduled.Count > 0)
                {
                    var item = scheduled.Peek();
                    if (now < item.Start) break;
                    if (!item.Started)
                    {
                        item.Started = true;
                        currentStreamSource = item.Source;
                        if (!streamStarted)
                        {
                            streamStarted = true;
                            onStreamStarted?.Invoke();
                            if (token != generation) yield break;
                        }
                        StreamClipStarted?.Invoke(item.Sequence);
                        if (token != generation) yield break;
                    }
                    if (now < item.End) break;
                    scheduled.Dequeue();
                    item.Source.Stop();
                    item.Source.clip = null;
                    Destroy(item.Clip);
                    currentStreamSource = null;
                    StreamClipFinished?.Invoke(item.Sequence);
                    if (token != generation) yield break;
                }

                // Keep the next clip scheduled before the current one ends.
                // The mixer handles the boundary even if the main thread misses a frame.
                while (queued.Count > 0 && scheduled.Count < 2)
                {
                    var item = queued.Dequeue();
                    item.Source = scheduled.Count == 0 || scheduled.Peek().Source != audioSource
                        ? audioSource : GetSecondSource();
                    item.Start = nextStart > now ? nextStart : now + ScheduleLeadSeconds;
                    double pitch = Math.Max(.01, item.Source.pitch);
                    item.End = item.Start + item.Clip.samples / (item.Clip.frequency * pitch);
                    item.Source.clip = item.Clip;
                    item.Source.volume = settings.AudioVolume;
                    item.Source.PlayScheduled(item.Start);
                    scheduled.Enqueue(item);
                    nextStart = item.End;
                }

                if (scheduled.Count == 0) break;
                yield return null;
            }
            playback = null;
            if (streamEnded) FinishStream(token);
        }

        private void FinishStream(int token)
        {
            if (token != generation) return;
            streamEnded = false;
            var finished = onStreamFinished;
            onStreamStarted = null; onStreamFinished = null; onStreamFailed = null;
            finished?.Invoke();
        }

        private IEnumerator DownloadAndPlay(string audioUrl, int token, Action onStarted, Action onFinished, Action<string> onFailed)
        {
            string url;
            try { url = AvatarUrlResolver.Resolve(settings.ResolveBackendHttpBaseUrl(), audioUrl); }
            catch (Exception ex) { onFailed(ex.Message); yield break; }
            using (var request = UnityWebRequestMultimedia.GetAudioClip(url, AudioType.WAV))
            {
                request.timeout = Mathf.CeilToInt(settings.DownloadTimeoutSeconds);
                yield return request.SendWebRequest();
                if (token != generation) yield break;
                if (request.result != UnityWebRequest.Result.Success) { onFailed("WAV download failed (HTTP " + request.responseCode + ")"); yield break; }
                runtimeClip = DownloadHandlerAudioClip.GetContent(request);
                if (runtimeClip == null) { onFailed("Downloaded WAV could not be decoded"); yield break; }
                audioSource.clip = runtimeClip; audioSource.volume = settings.AudioVolume; audioSource.Play(); onStarted();
                while (token == generation && audioSource.isPlaying) yield return null;
                if (token == generation) onFinished();
            }
        }
    }

    public static class WavClipDecoder
    {
        public static AudioClip Decode(byte[] wav, string name)
        {
            if (wav == null || wav.Length < 44 || wav[0] != 'R' || wav[1] != 'I' || wav[2] != 'F' || wav[3] != 'F') throw new ArgumentException("Invalid WAV header");
            var offset = 12; var channels = 0; var sampleRate = 0; var bits = 0; var dataOffset = -1; var dataLength = 0;
            while (offset + 8 <= wav.Length)
            {
                var id = System.Text.Encoding.ASCII.GetString(wav, offset, 4); var length = BitConverter.ToInt32(wav, offset + 4); offset += 8;
                if (length < 0 || offset + length > wav.Length) throw new ArgumentException("Invalid WAV chunk");
                if (id == "fmt ") { if (length < 16) throw new ArgumentException("Invalid WAV format"); channels = BitConverter.ToInt16(wav, offset + 2); sampleRate = BitConverter.ToInt32(wav, offset + 4); bits = BitConverter.ToInt16(wav, offset + 14); }
                if (id == "data") { dataOffset = offset; dataLength = length; break; }
                offset += length + (length & 1);
            }
            if (channels < 1 || channels > 2 || sampleRate < 8000 || bits != 16 || dataOffset < 0 || dataLength <= 0) throw new ArgumentException("Only PCM16 mono/stereo WAV is supported");
            var samples = new float[dataLength / 2];
            for (var i = 0; i < samples.Length; i++) samples[i] = BitConverter.ToInt16(wav, dataOffset + i * 2) / 32768f;
            var clip = AudioClip.Create(name, samples.Length / channels, channels, sampleRate, false);
            clip.SetData(samples, 0); return clip;
        }
    }
}
