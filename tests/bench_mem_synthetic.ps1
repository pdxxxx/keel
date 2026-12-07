# Offline, deterministic synthetic comparison. Run with:
# pwsh -File tests/bench_mem_synthetic.ps1
param([string]$Baseline = '831569a5c9d950a63a26dbaa79925fc2c839a54c')
$ErrorActionPreference='Stop'
$source = Split-Path -Parent $PSScriptRoot
$original=$env:USERPROFILE
$variables = @('CARGO_HOME','RUSTUP_HOME','HOME','USERPROFILE','KEEL_CEILING_DIRS','CARGO_NET_OFFLINE','CARGO_TARGET_DIR','KEEL_MEM_DIRS','KEEL_MEM_EXCLUDE_SESSION','CLAUDE_SESSION_ID','CODEX_THREAD_ID')
$saved = @{}; foreach ($name in $variables) { $saved[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
Push-Location $source
$tmp=Join-Path ([IO.Path]::GetTempPath()) ('keel-search-bench-'+[Guid]::NewGuid().ToString('N'))
try{
 if(-not $env:CARGO_HOME){$env:CARGO_HOME=Join-Path $original '.cargo'};if(-not $env:RUSTUP_HOME){$env:RUSTUP_HOME=Join-Path $original '.rustup'}
 $testHome=Join-Path $tmp 'home'; $root=Join-Path $tmp 'synthetic'; [void][IO.Directory]::CreateDirectory($testHome); [void][IO.Directory]::CreateDirectory((Join-Path $root '.keel')); [void][IO.Directory]::CreateDirectory((Join-Path $root 'notes'));
 $env:HOME=$testHome;$env:USERPROFILE=$testHome;$env:KEEL_CEILING_DIRS=$tmp;$env:CARGO_NET_OFFLINE='true';$env:CARGO_TARGET_DIR=Join-Path $source 'target/bench-mem-synthetic';foreach ($name in @('KEEL_MEM_DIRS','KEEL_MEM_EXCLUDE_SESSION','CLAUDE_SESSION_ID','CODEX_THREAD_ID')) { [Environment]::SetEnvironmentVariable($name, $null, 'Process') }
 [IO.File]::WriteAllText((Join-Path $root '.keel\config.yaml'),('version: 1'+[Environment]::NewLine+'memory: {sources: [notes]}'))
 $fixture=@'
const fs=require('node:fs'),path=require('node:path');const dir=process.argv[1];
for(let i=0;i<220;i++){let out='';for(let j=0;j<100;j++){let text = 'synthetic module release refactor package dependency runtime accepted '+i+' '+j; if((i*19+j)%53===0)text+=' verify gate timeout';else if(j%8===0)text+=' verify over here';out+=JSON.stringify({role:j%2===0?'user':'assistant',text,timestamp:'2025-04-01T00:00:00Z'})+'\n'}fs.writeFileSync(path.join(dir,i+'.jsonl'),out)}
'@
 & node -e $fixture (Join-Path $root 'notes');if($LASTEXITCODE -ne 0){exit $LASTEXITCODE}
 $archive=Join-Path $tmp 'baseline.zip'; & git archive --format=zip --output=$archive $Baseline;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE}
 $oldSrc=Join-Path $tmp 'oldSrc';Expand-Archive -LiteralPath $archive -DestinationPath $oldSrc
 Push-Location $oldSrc;try{& cargo build --release --locked --offline --bin keel;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE}}finally{Pop-Location}
 $bin=Join-Path $env:CARGO_TARGET_DIR 'release\keel.exe';$old=Join-Path $tmp 'old.exe';Copy-Item -LiteralPath $bin -Destination $old
 & cargo build --release --locked --offline --bin keel;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE};$new=Join-Path $tmp 'new.exe';Copy-Item -LiteralPath $bin -Destination $new
 function Measure-Search([string]$program){$sw=[Diagnostics.Stopwatch]::StartNew();$output=& $program -C $root --json mem search 'verify gate timeout' --scope all --source custom;$sw.Stop();if($LASTEXITCODE -ne 0 -or -not $output){throw 'Synthetic search failed'};return $sw.Elapsed.TotalMilliseconds}
 [void](Measure-Search $old);[void](Measure-Search $new);$oldMs=@();$newMs=@()
 for($i=0;$i -lt 7;$i++){if($i%2){$newMs+=Measure-Search $new;$oldMs+=Measure-Search $old}else{$oldMs+=Measure-Search $old;$newMs+=Measure-Search $new}}
 [ordered]@{baseline=$Baseline;scope='synthetic custom JSONL, 220 files / 22000 turns, release, median of 7 warm subprocesses';baselineMs=[Math]::Round(($oldMs|Sort-Object)[3],2);currentMs=[Math]::Round(($newMs|Sort-Object)[3],2)}|ConvertTo-Json -Compress
} finally {
  Pop-Location
  foreach ($name in $variables) { [Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process') }
  if(Test-Path -LiteralPath $tmp){Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue}
}
