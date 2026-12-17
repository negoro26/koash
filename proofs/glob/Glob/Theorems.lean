import Glob.FindProof

namespace Glob

theorem greedy_correct (ts : List Tok) (s : List Char) : g0 ts s = true ↔ M ts s := g0_iff ts s

theorem prefix_correct (ts : List Tok) (s : List Char) (longest : Bool) :
    fastPrefix ts s longest = specPrefix ts s longest := prefix_ok ts s longest

theorem suffix_correct (ts : List Tok) (s : List Char) (longest : Bool) :
    fastSuffix ts s longest = specSuffix ts s longest := suffix_ok ts s longest

theorem find_correct (ts : List Tok) (s : List Char) (lo : Nat) :
    fastFind ts s lo = specFind ts s lo := find_ok ts s lo

#print axioms greedy_correct
#print axioms prefix_correct
#print axioms suffix_correct
#print axioms find_correct

end Glob
