import Glob.Find

open Glob

def parseNat (s : String) : Nat := s.toNat?.getD 0

def parseTok (w : String) : Tok :=
  if w == "S" then .star
  else if w == "A" then .any
  else if w.startsWith "L" then .lit (Char.ofNat (parseNat (w.drop 1).toString))
  else
    let neg := (w.drop 1).startsWith "1"
    let body := (w.drop 3).toString.splitOn ","
    let ranges : List (Nat × Nat) := body.filterMap fun r =>
      match r.splitOn "-" with
      | [a, b] => some (parseNat a, parseNat b)
      | _ => none
    .cls neg fun c => ranges.any fun (a, b) => a ≤ c.toNat && c.toNat ≤ b

def parseToks (s : String) : List Tok :=
  (s.splitOn " ").filter (· ≠ "") |>.map parseTok

def parseStr (s : String) : List Char :=
  (s.splitOn " ").filter (· ≠ "") |>.map fun w => Char.ofNat (parseNat w)

def bytesBefore (s : List Char) (k : Nat) : Nat :=
  (s.take k).foldl (fun a c => a + c.utf8Size) 0

def showOpt (s : List Char) : Option Nat → String
  | none => "-"
  | some k => toString (bytesBefore s k)

def loOfBytes (s : List Char) (f : Nat) : Option Nat :=
  if f > bytesBefore s s.length then none
  else (List.range (s.length + 1)).find? fun k => decide (f ≤ bytesBefore s k)

def runLine (line : String) : String :=
  match line.splitOn "\t" with
  | [op, toks, str, arg] =>
    let ts := parseToks toks
    let s := parseStr str
    match op with
    | "m" => if g0 ts s then "1" else "0"
    | "ps" => showOpt s (fastPrefix ts s false)
    | "pl" => showOpt s (fastPrefix ts s true)
    | "ss" => showOpt s (fastSuffix ts s false)
    | "sl" => showOpt s (fastSuffix ts s true)
    | "f" =>
      match loOfBytes s (parseNat arg) with
      | none => "-"
      | some lo =>
        match fastFind ts s lo with
        | none => "-"
        | some (b, e) => s!"{bytesBefore s b} {bytesBefore s e}"
    | _ => "?"
  | _ => "?"

partial def loop (h : IO.FS.Stream) (o : IO.FS.Stream) : IO Unit := do
  let line ← h.getLine
  if line.isEmpty then return
  let line := line.trimAsciiEnd.toString
  o.putStrLn (runLine line)
  loop h o

def main : IO Unit := do
  let i ← IO.getStdin
  let o ← IO.getStdout
  loop i o
  o.flush
