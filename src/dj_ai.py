"""Keel's music helper: the AI that listens to songs on this computer.

    python dj_ai.py fetch             download the models (needs the network once)
    python dj_ai.py listen            hear /out/todo.txt, write /out/<n>.json
    python dj_ai.py text              place /out/query.txt among the songs
    python dj_ai.py karaoke-fetch     download the singer-removing model (once)
    python dj_ai.py karaoke           /out/todo.txt without singers, as /out/<n>.mp3

Moods, vocal or instrumental, danceability and style come from Essentia's
Discogs-EffNet models. "Sounds like these words" comes from CLAP
(laion/larger_clap_music), which puts songs and sentences in one space, the
way Photos finds pictures from a sentence. After fetch, nothing here uses the
network.
"""

import json
import os
import sys
import urllib.request

MODELS = os.environ.get("KEEL_MODELS", "/models")
ESSENTIA = "https://essentia.upf.edu/models"
EMBEDDER = ("feature-extractors/discogs-effnet", "discogs-effnet-bs64-1")
# Each head: (folder, file, the class whose chance Keel keeps).
HEADS = {
    "happy": ("mood_happy", "mood_happy-discogs-effnet-1", "happy"),
    "sad": ("mood_sad", "mood_sad-discogs-effnet-1", "sad"),
    "relaxed": ("mood_relaxed", "mood_relaxed-discogs-effnet-1", "relaxed"),
    "aggressive": ("mood_aggressive", "mood_aggressive-discogs-effnet-1", "aggressive"),
    "party": ("mood_party", "mood_party-discogs-effnet-1", "party"),
    "dance": ("danceability", "danceability-discogs-effnet-1", "danceable"),
    "instrumental": ("voice_instrumental", "voice_instrumental-discogs-effnet-1", "instrumental"),
}
STYLES = ("genre_discogs400", "genre_discogs400-discogs-effnet-1")
CLAP = "laion/larger_clap_music"


def say(text):
    print(text, file=sys.stderr, flush=True)


def fetch_file(url, path):
    if os.path.exists(path) and os.path.getsize(path) > 0:
        return
    tmp = path + ".part"
    urllib.request.urlretrieve(url, tmp)
    os.replace(tmp, path)


def fetch():
    os.makedirs(MODELS, exist_ok=True)
    folder, name = EMBEDDER
    fetch_file(f"{ESSENTIA}/{folder}/{name}.pb", f"{MODELS}/{name}.pb")
    for folder, name, _ in list(HEADS.values()) + [STYLES + (None,)]:
        for ext in ("pb", "json"):
            fetch_file(f"{ESSENTIA}/classification-heads/{folder}/{name}.{ext}", f"{MODELS}/{name}.{ext}")
    from transformers import ClapModel, ClapProcessor

    ClapModel.from_pretrained(CLAP)
    ClapProcessor.from_pretrained(CLAP)
    print("ok")


def head_parts(name):
    """The head's input, output and class names, from its own description."""
    with open(f"{MODELS}/{name}.json") as f:
        meta = json.load(f)
    schema = meta.get("schema", {})
    inputs = schema.get("inputs") or [{"name": "model/Placeholder"}]
    outputs = schema.get("outputs") or [{"name": "model/Softmax", "output_purpose": "predictions"}]
    out = next((o for o in outputs if o.get("output_purpose") == "predictions"), outputs[0])
    return inputs[0]["name"], out["name"], meta.get("classes", [])


class Ears:
    def __init__(self):
        import essentia

        essentia.log.warningActive = False
        essentia.log.infoActive = False
        from essentia.standard import TensorflowPredict2D, TensorflowPredictEffnetDiscogs

        self.embed = TensorflowPredictEffnetDiscogs(
            graphFilename=f"{MODELS}/{EMBEDDER[1]}.pb", output="PartitionedCall:1"
        )
        self.heads = {}
        for key, (_, name, keep) in HEADS.items():
            given, taken, classes = head_parts(name)
            model = TensorflowPredict2D(graphFilename=f"{MODELS}/{name}.pb", input=given, output=taken)
            self.heads[key] = (model, classes.index(keep) if keep in classes else 0)
        given, taken, classes = head_parts(STYLES[1])
        self.styles = (TensorflowPredict2D(graphFilename=f"{MODELS}/{STYLES[1]}.pb", input=given, output=taken), classes)
        self.clap = None

    def clap_parts(self):
        if self.clap is None:
            import torch
            from transformers import ClapModel, ClapProcessor

            torch.set_num_threads(1)
            self.clap = (ClapModel.from_pretrained(CLAP).eval(), ClapProcessor.from_pretrained(CLAP), torch)
        return self.clap

    def song(self, path):
        import numpy as np
        from essentia.standard import MonoLoader

        audio = MonoLoader(filename=path, sampleRate=16000, resampleQuality=4)()
        if len(audio) < 16000 * 5:
            return None
        frames = self.embed(audio)
        heard = {}
        for key, (model, index) in self.heads.items():
            heard[key] = round(float(np.mean(model(frames), axis=0)[index]), 3)
        model, classes = self.styles
        chances = np.mean(model(frames), axis=0)
        top = np.argsort(chances)[::-1][:3]
        heard["styles"] = [[classes[i], round(float(chances[i]), 3)] for i in top if i < len(classes)]
        heard["clap"] = self.sound_place(path)
        return heard

    def sound_place(self, path):
        """Where the song sits among words: three ten-second moments, averaged."""
        import numpy as np
        from essentia.standard import MonoLoader

        model, processor, torch = self.clap_parts()
        audio = MonoLoader(filename=path, sampleRate=48000, resampleQuality=4)()
        ten = 48000 * 10
        if len(audio) <= ten:
            moments = [audio]
        else:
            moments = [audio[int((len(audio) - ten) * at): int((len(audio) - ten) * at) + ten] for at in (0.3, 0.5, 0.7)]
        moments = [np.asarray(m, dtype=np.float32) for m in moments]
        try:
            inputs = processor(audio=moments, sampling_rate=48000, return_tensors="pt")
        except TypeError:
            inputs = processor(audios=moments, sampling_rate=48000, return_tensors="pt")
        with torch.no_grad():
            places = model.get_audio_features(**inputs)
        place = torch.nn.functional.normalize(places.mean(dim=0), dim=0)
        return [round(float(v), 4) for v in place.tolist()]


def listen():
    ears = Ears()
    with open("/out/todo.txt") as f:
        lines = [line.rstrip("\n").split("\t", 1) for line in f if "\t" in line]
    for n, rel in lines:
        try:
            heard = ears.song(f"/music/{rel}")
        except Exception as error:  # one unreadable song does not stop the rest
            say(f"{rel}: {error}")
            heard = None
        with open(f"/out/{n}.json", "w") as f:
            json.dump(heard, f)
    print("ok")


def text():
    import torch
    from transformers import ClapModel, ClapProcessor

    with open("/out/query.txt") as f:
        words = f.read().strip()
    model = ClapModel.from_pretrained(CLAP).eval()
    processor = ClapProcessor.from_pretrained(CLAP)
    inputs = processor(text=[words], return_tensors="pt", padding=True)
    with torch.no_grad():
        place = torch.nn.functional.normalize(model.get_text_features(**inputs)[0], dim=0)
    print("place " + json.dumps([round(float(v), 4) for v in place.tolist()]))


def karaoke_fetch():
    """Download the model that takes the singer out (Demucs htdemucs)."""
    from demucs.pretrained import get_model

    get_model("htdemucs")
    print("ok")


def without_singer(model, path):
    """The song with its vocals taken out, as 16-bit stereo at the model's rate."""
    import numpy as np
    import torch
    from demucs.apply import apply_model
    from essentia.standard import AudioLoader, Resample

    audio, rate = AudioLoader(filename=path)()[:2]
    audio = np.asarray(audio, dtype=np.float32)
    if audio.ndim == 1:
        audio = np.stack([audio, audio], axis=1)
    if int(rate) != model.samplerate:
        audio = np.stack(
            [Resample(inputSampleRate=float(rate), outputSampleRate=float(model.samplerate))(np.ascontiguousarray(audio[:, c])) for c in range(2)],
            axis=1,
        )
    wav = torch.from_numpy(np.ascontiguousarray(audio[:, :2].T))
    ref = wav.mean(0)
    mean, std = ref.mean(), ref.std() + 1e-8
    with torch.no_grad():
        parts = apply_model(model, ((wav - mean) / std)[None], device="cpu", split=True, overlap=0.25, progress=False)[0]
    parts = parts * std + mean
    voice = model.sources.index("vocals")
    rest = sum(parts[i] for i in range(len(model.sources)) if i != voice)
    return (rest.clamp(-1, 1).T.numpy() * 32767).astype(np.int16)


def karaoke():
    """Each song in /out/todo.txt without its singer, as /out/<n>.mp3."""
    import lameenc
    import torch
    from demucs.pretrained import get_model

    torch.set_num_threads(2)
    model = get_model("htdemucs")
    model.eval()
    with open("/out/todo.txt") as f:
        lines = [line.rstrip("\n").split("\t", 1) for line in f if "\t" in line]
    for n, rel in lines:
        try:
            pcm = without_singer(model, f"/music/{rel}")
            encoder = lameenc.Encoder()
            encoder.set_bit_rate(192)
            encoder.set_in_sample_rate(model.samplerate)
            encoder.set_channels(2)
            encoder.set_quality(2)
            data = encoder.encode(pcm.tobytes()) + encoder.flush()
            with open(f"/out/{n}.mp3.part", "wb") as f:
                f.write(data)
            os.replace(f"/out/{n}.mp3.part", f"/out/{n}.mp3")
        except Exception as error:  # one unreadable song does not stop the rest
            say(f"{rel}: {error}")
    print("ok")


if __name__ == "__main__":
    {"fetch": fetch, "listen": listen, "text": text, "karaoke-fetch": karaoke_fetch, "karaoke": karaoke}[sys.argv[1]]()
