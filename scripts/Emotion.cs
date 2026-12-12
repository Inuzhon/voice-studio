#:property TargetFramework=net10.0
#:property PublishAot=false
#:property PublishSingleFile=false
#:package Microsoft.ML.OnnxRuntime@1.23.2

using Microsoft.ML.OnnxRuntime;
using Microsoft.ML.OnnxRuntime.Tensors;
using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

Console.InputEncoding = new UTF8Encoding(false);
Console.OutputEncoding = new UTF8Encoding(false);
if (args.Length is < 1 or > 2 || args[0] == "--help")
{
    Console.Error.WriteLine("Emotion <model-dir> [clip.wav]   Без WAV читает по пути на строку.");
    return args.Length == 1 ? 0 : 2;
}
string Verified(string name, string hash)
{
    string file = Path.Combine(args[0],name);
    using var stream = File.OpenRead(file);
    if (!Convert.ToHexString(SHA256.HashData(stream)).Equals(hash,StringComparison.OrdinalIgnoreCase))
        throw new InvalidDataException($"Проверь SHA-256 файла {name}");
    return file;
}
var model = Verified("emotion2vec_plus_base.onnx","a9ddcc2f4254c3da1dc2a51ea5e38df32e2a84724519e343499f05f0ea2b3506");
var head = JsonSerializer.Deserialize<Head>(File.ReadAllBytes(Verified("emotion2vec_head.json",
    "69666FF0D2873F016F5A8187B685E32A2C419130876BF97B069C981C44CFE02C")))!;
using var options = new SessionOptions { InterOpNumThreads = 1, IntraOpNumThreads = 3 };
using var session = new InferenceSession(model,options);
string Infer(string path)
{
    if (!File.Exists(path) || !Path.GetExtension(path).Equals(".wav", StringComparison.OrdinalIgnoreCase))
        throw new InvalidDataException("Выбери WAV");
    var info = new ProcessStartInfo("ffmpeg") {
        CreateNoWindow = true, RedirectStandardOutput = true, UseShellExecute = false,
        ArgumentList = {"-nostdin","-v","error","-protocol_whitelist","file","-f","wav","-i",path,
            "-t","30","-vn","-ac","1","-ar","16000","-f","f32le","pipe:1"}
    };
    using var process = Process.Start(info)!;
    using var buf = new MemoryStream();
    process.StandardOutput.BaseStream.CopyTo(buf);
    process.WaitForExit();
    if (process.ExitCode != 0 || buf.Length < 4 * 4000 || buf.Length > 4 * 480000)
        throw new InvalidDataException("Нужно от 0,25 с звука");
    var samples = new float[buf.Length / 4];
    Buffer.BlockCopy(buf.GetBuffer(),0,samples,0,(int)buf.Length);
    var tensor = new DenseTensor<float>(samples,new[] {1,samples.Length});
    using var result = session.Run(new[] {NamedOnnxValue.CreateFromTensor(session.InputMetadata.Keys.Single(),tensor)});
    var features = result.First().AsTensor<float>();
    int width = head.weight[0].Length;
    if (features.Rank != 3 || features.Dimensions[2] != width || features.Dimensions[1] < 1)
        throw new InvalidDataException("Неожиданный выход ONNX");
    var mean = new double[width];
    int frames = features.Dimensions[1];
    for (int i=0; i<features.Length; i++) mean[i % width] += features.GetValue(i) / frames;
    var logits = head.weight.Select((weights,i)=>head.bias[i]+weights.Zip(mean,(x,y)=>x*y).Sum()).ToArray();
    var max = logits.Max();
    var scores = logits.Select(x=>Math.Exp(x-max)).ToArray();
    double total = scores.Sum();
    return JsonSerializer.Serialize(head.labels.Select((label,i)=>(label,p:scores[i]/total))
        .OrderByDescending(entry=>entry.p).ToDictionary(entry=>entry.label,entry=>entry.p));
}
if (args.Length==2) Console.WriteLine(Infer(args[1]));
else while (Console.ReadLine() is string line)
{
    try {Console.WriteLine(Infer(line));}
    catch (Exception ex) {Console.Error.WriteLine(ex.Message); Console.WriteLine("{}");}
}
return 0;
record Head(string[] labels, double[] bias, double[][] weight);
