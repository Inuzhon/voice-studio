#:property TargetFramework=net10.0
#:property PublishAot=false
using System.Diagnostics;
using System.Text;
using System.Text.Json;

if (args.Length is < 4 or > 5)
    throw new ArgumentException("CompareInference.cs -- DATA NATIVE_DATA NATIVE_EXE GIGAAM_EXE [COUNT]");
var data = Path.GetFullPath(args[0]);
var native = Path.GetFullPath(args[1]);
int count = args.Length == 5 ? int.Parse(args[4]) : 100;
if (count is < 1 or > 100) throw new ArgumentOutOfRangeException(nameof(count));
var files = Directory.GetFiles(Path.Combine(data, "cast100/qwen/fixed"), "*.wav")
    .Order(StringComparer.Ordinal).Take(count).ToArray();
if (files.Length != count) throw new InvalidDataException("Incomplete reference series");
string asr = Path.Combine(data, "gigaam");
string python = Path.Combine(asr, "runtime");
string home = File.ReadLines(Path.Combine(python,"pyvenv.cfg")).Single(x => x.StartsWith("home = "))[7..];
string emotion = Path.Combine(data, "emotion");
using var speech = new Worker(args[3], [asr], "GIGAAM\t", new() {
    ["PATH"]=home+Path.PathSeparator+Environment.GetEnvironmentVariable("PATH"),
    ["PYTHONHOME"]=home, ["PYTHONPATH"]=Path.Combine(python,"Lib/site-packages"),
    ["PYTHONNOUSERSITE"]="1", ["PYTHONSAFEPATH"]="1", ["PYTHONUTF8"]="1",
    ["OMP_NUM_THREADS"]="2", ["MKL_NUM_THREADS"]="2"
});
using var emotions = new Worker(Path.Combine(emotion,"bin/Emotion.exe"), [emotion], "");
using var rust = new Worker(args[2], [native,"--serve"], "VOICE1\t");
int same = 0, sameTimes = 0, sameLabel = 0;
double minCosine = 1, maxError = 0, maxShift = 0;
double[] Vector(JsonElement v) => v.GetProperty("vector").EnumerateArray().Select(x=>x.GetDouble()).ToArray();
double Dot(double[] a, double[] b) => a.Zip(b, (x,y)=>x*y).Sum();
string Top(JsonElement e) => e.EnumerateObject().MaxBy(x=>x.Value.GetDouble()).Name;
foreach (var path in files)
{
    string Request(string operation) => JsonSerializer.Serialize(new{ operation,path });
    var a = speech.Invoke(Request("speech"));
    var b = rust.Invoke(Request("speech"));
    if (a.GetProperty("text").GetString() == b.GetProperty("text").GetString()) same++;
    var wa = a.GetProperty("words").EnumerateArray().ToArray();
    var wb = b.GetProperty("words").EnumerateArray().ToArray();
    if (wa.Select(w=>w.GetProperty("text").GetString()).SequenceEqual(wb.Select(w=>w.GetProperty("text").GetString())))
    {
        double shift = 0;
        foreach (var (left,right) in wa.Zip(wb))
            foreach (string field in new[]{"start","end"})
                shift = Math.Max(shift, Math.Abs(left.GetProperty(field).GetDouble()-right.GetProperty(field).GetDouble()));
        maxShift = Math.Max(shift,maxShift);
        if (shift < 1e-6) sameTimes++;
    }
    else Console.Error.WriteLine($"CTC {Path.GetFileName(path)}");
    var x = Vector(speech.Invoke(Request("speaker")));
    var y = Vector(rust.Invoke(Request("speaker")));
    if (x.Length!=256 || y.Length!=256) throw new InvalidDataException("WeSpeaker");
    minCosine = Math.Min(minCosine,Dot(x,y)/Math.Sqrt(Dot(x,x)*Dot(y,y)));
    var e = emotions.Invoke(path);
    var f = rust.Invoke(Request("emotion"));
    if (e.EnumerateObject().Count()!=9 || f.EnumerateObject().Count()!=9) throw new InvalidDataException("emotion2vec+");
    foreach(var item in e.EnumerateObject())
        maxError = Math.Max(maxError,Math.Abs(item.Value.GetDouble()-f.GetProperty(item.Name).GetDouble()));
    if(Top(e)==Top(f)) sameLabel++;
}
Console.WriteLine(JsonSerializer.Serialize(new{count,same,sameTimes,maxShift,minCosine,sameLabel,maxError,
    legacySeconds=speech.Seconds+emotions.Seconds,nativeSeconds=rust.Seconds}));
return same == count && sameTimes == count && minCosine > 0.999 && sameLabel == count && maxError < 0.0001 ? 0 : 1;

sealed class Worker : IDisposable
{
    readonly Process process;
    readonly string prefix;
    readonly Stopwatch timer = new();
    public double Seconds => timer.Elapsed.TotalSeconds;
    public Worker(string exe,string[] args,string marker,Dictionary<string,string>? env=null)
    {
        prefix=marker;
        var start=new ProcessStartInfo(Path.GetFullPath(exe)){
            UseShellExecute=false, CreateNoWindow=true, RedirectStandardInput=true,
            RedirectStandardOutput=true, StandardInputEncoding=new UTF8Encoding(false),
            StandardOutputEncoding=Encoding.UTF8
        };
        foreach(string arg in args) start.ArgumentList.Add(arg);
        if (env!=null) foreach(var kv in env) start.Environment[kv.Key]=kv.Value;
        process=Process.Start(start) ?? throw new IOException(exe);
    }
    public JsonElement Invoke(string line)
    {
        timer.Start();
        process.StandardInput.WriteLine(line);
        process.StandardInput.Flush();
        using var limit=new CancellationTokenSource(TimeSpan.FromMinutes(2));
        while(process.StandardOutput.ReadLineAsync(limit.Token).AsTask().GetAwaiter().GetResult() is string result)
        {
            if(!result.StartsWith(prefix,StringComparison.Ordinal)) continue;
            timer.Stop();
            var value=JsonSerializer.Deserialize<JsonElement>(result[prefix.Length..]);
            if (value.TryGetProperty("error",out var error)) throw new InvalidDataException(error.ToString());
            return value;
        }
        throw new EndOfStreamException(process.StartInfo.FileName);
    }
    public void Dispose()
    {
        process.StandardInput.Close();
        if (!process.WaitForExit(5000)) { process.Kill(true); process.WaitForExit(); }
        process.Dispose();
    }
}
