# Offline, deterministic synthetic comparison. Run with:
# pwsh -File tests/bench_mem_synthetic.ps1
param([string]$Baseline = 'd4eacbc', [string]$BaselineBinary, [string]$CurrentBinary)
if (-not $BaselineBinary -and $Baseline -notmatch '^[0-9a-fA-F]{7,40}$') { throw 'Baseline must be a short or full Git SHA.' }
if ($BaselineBinary) { $BaselineBinary = (Resolve-Path -LiteralPath $BaselineBinary).Path }
if ($CurrentBinary) { $CurrentBinary = (Resolve-Path -LiteralPath $CurrentBinary).Path }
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
 $env:HOME=$testHome;$env:USERPROFILE=$testHome;$env:KEEL_CEILING_DIRS=$tmp;$env:CARGO_NET_OFFLINE='true';foreach ($name in @('KEEL_MEM_DIRS','KEEL_MEM_EXCLUDE_SESSION','CLAUDE_SESSION_ID','CODEX_THREAD_ID')) { [Environment]::SetEnvironmentVariable($name, $null, 'Process') }
 [IO.File]::WriteAllText((Join-Path $root '.keel\config.yaml'),('version: 1'+[Environment]::NewLine+'memory: {sources: [notes]}'))
 $codexFixtures = Join-Path $testHome '.codex/sessions'
 [void][IO.Directory]::CreateDirectory($codexFixtures)
 $fixture=@'
const fs=require('node:fs'),path=require('node:path');const [dir,codex,repo]=process.argv.slice(1);
for(let i=0;i<220;i++){let out='';for(let j=0;j<100;j++){let text = 'synthetic module release refactor package dependency runtime accepted '+i+' '+j; if((i*19+j)%53===0)text+=' verify gate timeout';else if(j%8===0)text+=' verify over here';out+=JSON.stringify({role:j%2===0?'user':'assistant',text,timestamp:'2025-04-01T00:00:00Z'})+'\n'}fs.writeFileSync(path.join(dir,i+'.jsonl'),out);
const head=JSON.stringify({type:'session_meta',payload:{cwd:path.join(repo,'..','other-project')}});
const target=path.join(i%2===0?repo:path.join(repo,'..','other-project'),'src','lib.rs');
// Most tool calls refer to other workspaces. Distinct paths make the
// benchmark expose parsing overhead rather than only hitting a cache.
const unrelated=Array.from({length:100},(_,j)=>JSON.stringify({type:'response_item',payload:{type:'function_call',name:'read_file',arguments:JSON.stringify({path:path.join(repo,'..','unrelated',String(i),String(j),'source.ts')})}})+'\n').join('');
const late=JSON.stringify({type:'response_item',payload:{type:'function_call',name:'read_file',arguments:JSON.stringify({file_path:target})}});
fs.writeFileSync(path.join(codex,i+'.jsonl'),head+'\n'+out+unrelated+late+'\n');
}
'@
 & node -e $fixture (Join-Path $root 'notes') $codexFixtures $root;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE}
 $old=Join-Path $tmp 'old.exe'; $new=Join-Path $tmp 'new.exe'
 # Keep build targets separate so Cargo cannot reuse the other checkout's executable.
 $env:CARGO_TARGET_DIR=Join-Path $source ('target/bench-mem-baseline-'+$Baseline)
 if ($BaselineBinary) { Copy-Item -LiteralPath $BaselineBinary -Destination $old } else {
 $archive=Join-Path $tmp 'baseline.zip'; & git archive --format=zip --output=$archive $Baseline;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE}
 $oldSrc=Join-Path $tmp 'oldSrc';Expand-Archive -LiteralPath $archive -DestinationPath $oldSrc
 Push-Location $oldSrc;try{& cargo build --release --locked --offline --bin keel;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE}}finally{Pop-Location}
 $bin=Join-Path $env:CARGO_TARGET_DIR 'release\keel.exe';Copy-Item -LiteralPath $bin -Destination $old }
 $env:CARGO_TARGET_DIR=Join-Path $source 'target/bench-mem-current'
 if ($CurrentBinary) { Copy-Item -LiteralPath $CurrentBinary -Destination $new } else { & cargo build --release --locked --offline --bin keel;if($LASTEXITCODE -ne 0){exit $LASTEXITCODE};Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'release/keel.exe') -Destination $new }
 function Measure-Search([string]$program,[string]$dataSource,[string]$scope) {
   $sw=[Diagnostics.Stopwatch]::StartNew()
   $output=& $program -C $root --json mem search 'verify gate timeout' --scope $scope --source $dataSource
   $sw.Stop()
   if($LASTEXITCODE -ne 0 -or -not $output){throw 'Synthetic search failed'}
   $json=ConvertFrom-Json -InputObject ($output -join [Environment]::NewLine) -NoEnumerate
   $items=if($json -is [array]){ $json } elseif($json.PSObject.Properties['items']){ $json.items } elseif($json.PSObject.Properties['results']){ $json.results } else { throw 'Unexpected synthetic search output shape' }
   [pscustomobject]@{ms=$sw.Elapsed.TotalMilliseconds; hits=if($null -eq $items){0}else{@($items).Count}}
 }
 function Compare-Search([string]$dataSource,[string]$scope) {
   [void](Measure-Search $old $dataSource $scope);[void](Measure-Search $new $dataSource $scope)
   $oldRuns=@();$newRuns=@()
   for($i=0;$i -lt 7;$i++){
     if($i%2){$newRuns+=Measure-Search $new $dataSource $scope;$oldRuns+=Measure-Search $old $dataSource $scope}
     else{$oldRuns+=Measure-Search $old $dataSource $scope;$newRuns+=Measure-Search $new $dataSource $scope}
   }
   [ordered]@{
     baselineMs=[Math]::Round(($oldRuns.ms|Sort-Object)[3],2);currentMs=[Math]::Round(($newRuns.ms|Sort-Object)[3],2);
     baselineHits=$oldRuns[0].hits;currentHits=$newRuns[0].hits
   }
 }
 [ordered]@{baseline=$Baseline;scope='220 files / 22000 turns per scenario; Codex adds 22000 unrelated tool calls; release, median of 7 warm subprocesses';
    customAll=(Compare-Search 'custom' 'all'); oppositeHeadAll=(Compare-Search 'codex' 'all');
    oppositeHeadProject=(Compare-Search 'codex' 'project')
 }|ConvertTo-Json -Compress
} finally {
  Pop-Location
  foreach ($name in $variables) { [Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process') }
  if(Test-Path -LiteralPath $tmp){Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue}
}