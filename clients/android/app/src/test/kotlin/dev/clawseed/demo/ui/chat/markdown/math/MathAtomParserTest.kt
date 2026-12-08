package dev.clawseed.demo.ui.chat.markdown.math

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.contracts.ExperimentalContracts
import kotlin.contracts.contract

/** Tests for [MathParser] — LaTeX fragments → [MathAtom] tree. */
class MathAtomParserTest {

    private fun parse(s: String) = MathParser.parse(s)

    private fun group(atom: MathAtom): List<MathAtom> = when (atom) {
        is Group -> atom.atoms
        else -> listOf(atom)
    }

    @Test
    fun `empty input gives empty group`() {
        val result = parse("")
        assertEquals(Group(emptyList()), result)
    }

    @Test
    fun `single variable letter is a VARIABLE sym`() {
        val result = parse("x")
        assertEquals(Sym("x", SymKind.VARIABLE), result)
    }

    @Test
    fun `digits collapse into a single ORDINARY sym`() {
        val atoms = group(parse("123"))
        assertEquals(1, atoms.size)
        assertEquals(Sym("123", SymKind.ORDINARY), atoms[0])
    }

    @Test
    fun `greek letter command resolves to Unicode VARIABLE sym`() {
        assertEquals(Sym("α", SymKind.VARIABLE), parse("\\alpha"))
        assertEquals(Sym("π", SymKind.VARIABLE), parse("\\pi"))
        assertEquals(Sym("Σ", SymKind.ORDINARY), parse("\\Sigma"))
    }

    @Test
    fun `unknown command renders as literal backslash-name`() {
        val atom = parse("\\wibble")
        assertEquals(Sym("\\wibble", SymKind.ORDINARY), atom)
    }

    @Test
    fun `stray math delimiters render nothing`() {
        // `\[x\]` reaches the parser when a model nests delimiters; only `x` should remain.
        val atom = parse("\\[x\\]")
        val symbols = (atom as Group).atoms.filterIsInstance<Sym>()
        assertEquals(listOf(Sym("x", SymKind.VARIABLE)), symbols)
    }

    @Test
    fun `superscript single char`() {
        val atom = parse("x^2")
        checkTrue(atom is Script)
        assertEquals(Sym("x", SymKind.VARIABLE), atom.base)
        assertEquals(Sym("2", SymKind.ORDINARY), atom.sup)
        assertEquals(null, atom.sub)
    }

    @Test
    fun `subscript single char`() {
        val atom = parse("x_i")
        checkTrue(atom is Script)
        assertEquals(Sym("i", SymKind.VARIABLE), atom.sub)
    }

    @Test
    fun `sub and sup attached to same base`() {
        val atom = parse("x_i^2")
        checkTrue(atom is Script)
        assertEquals(Sym("i", SymKind.VARIABLE), atom.sub)
        assertEquals(Sym("2", SymKind.ORDINARY), atom.sup)
    }

    @Test
    fun `superscript with braces groups the whole expression`() {
        val atom = parse("e^{i\\pi}")
        checkTrue(atom is Script)
        val sup = atom.sup as Group
        assertEquals(2, sup.atoms.size)
        assertEquals(Sym("i", SymKind.VARIABLE), sup.atoms[0])
        assertEquals(Sym("π", SymKind.VARIABLE), sup.atoms[1])
    }

    @Test
    fun `fraction parses numerator and denominator`() {
        val atom = parse("\\frac{a}{b}")
        checkTrue(atom is Frac)
        assertEquals(Sym("a", SymKind.VARIABLE), atom.num)
        assertEquals(Sym("b", SymKind.VARIABLE), atom.den)
    }

    @Test
    fun `nested fractions`() {
        val atom = parse("\\frac{\\frac{1}{2}}{3}")
        checkTrue(atom is Frac)
        checkTrue(atom.num is Frac)
    }

    @Test
    fun `sqrt with and without index`() {
        val plain = parse("\\sqrt{x}")
        checkTrue(plain is Radical)
        assertEquals(null, plain.index)
        assertEquals(Sym("x", SymKind.VARIABLE), plain.radicand)

        val withIndex = parse("\\sqrt[3]{x}")
        checkTrue(withIndex is Radical)
        assertEquals(Sym("3", SymKind.ORDINARY), withIndex.index)
    }

    @Test
    fun `sum with subscript and superscript produces LargeOp with limits`() {
        val atom = parse("\\sum_{i=0}^{n} i")
        val first = (atom as Group).atoms[0]
        checkTrue(first is LargeOp)
        assertEquals("∑", first.symbol)
        assertNotNull(first.sub)
        assertNotNull(first.sup)
    }

    @Test
    fun `integral with limits`() {
        val atom = parse("\\int_a^b f(x) dx")
        val atoms = (atom as Group).atoms
        val op = atoms[0]
        checkTrue(op is LargeOp)
        assertEquals("∫", op.symbol)
        assertEquals(Sym("a", SymKind.VARIABLE), op.sub)
        assertEquals(Sym("b", SymKind.VARIABLE), op.sup)
    }

    @Test
    fun `left and right parens`() {
        val atom = parse("\\left( x + 1 \\right)")
        checkTrue(atom is Delim)
        assertEquals("(", atom.left)
        assertEquals(")", atom.right)
    }

    @Test
    fun `left and right with dot is empty delim`() {
        val atom = parse("\\left. x \\right|")
        checkTrue(atom is Delim)
        assertEquals("", atom.left)
        assertEquals("|", atom.right)
    }

    @Test
    fun `mathbb maps uppercase letters to double-struck via Styled`() {
        val atom = parse("\\mathbb{R}")
        checkTrue(atom is Styled)
        assertEquals(MathStyle.DOUBLE_STRUCK, atom.style)
    }

    @Test
    fun `text preserves spaces`() {
        val atom = parse("\\text{hello world}")
        checkTrue(atom is Styled)
        assertEquals(MathStyle.TEXT, atom.style)
        val inner = atom.atoms.single() as Sym
        assertEquals("hello world", inner.text)
    }

    @Test
    fun `function name sin is a FUNCTION sym`() {
        val atom = parse("\\sin")
        assertEquals(Sym("sin", SymKind.FUNCTION), atom)
    }

    @Test
    fun `lim is a LargeOp with subscript`() {
        val atom = parse("\\lim_{x \\to 0} f(x)")
        val lim = (atom as Group).atoms[0]
        checkTrue(lim is LargeOp)
        assertEquals("lim", lim.symbol)
        assertNotNull(lim.sub)
    }

    @Test
    fun `arrow relation`() {
        val atom = parse("a \\to b")
        val atoms = (atom as Group).atoms
        assertEquals(Sym("⟶", SymKind.REL_OP), atoms[1])
    }

    @Test
    fun `quadratic formula full parse does not throw`() {
        val atom = parse("x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}")
        val atoms = (atom as Group).atoms
        assertEquals(Sym("x", SymKind.VARIABLE), atoms[0])
        assertEquals(Sym("=", SymKind.REL_OP), atoms[1])
        checkTrue(atoms[2] is Frac)
    }

    @Test
    fun `unmatched opening brace does not throw`() {
        val atom = parse("\\frac{a")
        checkTrue(atom is Frac)
    }

    @Test
    fun `primes collapse into single sym`() {
        val atom = parse("f''")
        checkTrue(atom is Script)
        val sup = atom.sup as Sym
        assertEquals("′′", sup.text)
    }

    @Test
    fun `hat accent produces Accent HAT`() {
        val atom = parse("\\hat{x}")
        checkTrue(atom is Accent)
        assertEquals(AccentKind.HAT, atom.kind)
        assertEquals(Sym("x", SymKind.VARIABLE), atom.base)
    }

    @Test
    fun `overline widens across content`() {
        val atom = parse("\\overline{AB}")
        checkTrue(atom is Accent)
        assertEquals(AccentKind.OVERLINE, atom.kind)
    }

    @Test
    fun `binom parses as parenthesized borderless frac`() {
        val atom = parse("\\binom{n}{k}")
        checkTrue(atom is Delim)
        assertEquals("(", atom.left)
        assertEquals(")", atom.right)
        val frac = atom.content as Frac
        checkTrue(!frac.drawBar)
        assertEquals(Sym("n", SymKind.VARIABLE), frac.num)
        assertEquals(Sym("k", SymKind.VARIABLE), frac.den)
    }

    @Test
    fun `pmatrix 2x2 parses rows and cells`() {
        val atom = parse("\\begin{pmatrix} a & b \\\\ c & d \\end{pmatrix}")
        checkTrue(atom is Matrix)
        assertEquals(MatrixDelim.PAREN, atom.delim)
        assertEquals(2, atom.rows.size)
        assertEquals(2, atom.rows[0].size)
        assertEquals(Sym("a", SymKind.VARIABLE), atom.rows[0][0])
        assertEquals(Sym("d", SymKind.VARIABLE), atom.rows[1][1])
    }

    @Test
    fun `cases environment produces left-aligned matrix with left brace`() {
        val atom = parse("\\begin{cases} x & x > 0 \\\\ 0 & \\text{else} \\end{cases}")
        checkTrue(atom is Matrix)
        assertEquals(MatrixDelim.CASES, atom.delim)
        assertEquals(MatrixAlign.LEFT, atom.alignMode)
    }

    @Test
    fun `aligned uses ALIGN_RL mode and no delimiters`() {
        val atom = parse("\\begin{aligned} x &= 1 \\\\ y &= 2 \\end{aligned}")
        checkTrue(atom is Matrix)
        assertEquals(MatrixDelim.NONE, atom.delim)
        assertEquals(MatrixAlign.ALIGN_RL, atom.alignMode)
        assertEquals(2, atom.rows.size)
    }

    @Test
    fun `unknown environment swallows body without crashing`() {
        val atom = parse("\\begin{unknown} x + y \\end{unknown}")
        checkTrue(atom is Group)
        checkTrue(atom.atoms.isEmpty())
    }

    @Test
    fun `unclosed matrix still returns Matrix with collected rows`() {
        val atom = parse("\\begin{pmatrix} a & b")
        checkTrue(atom is Matrix)
        assertEquals(1, atom.rows.size)
        assertEquals(2, atom.rows[0].size)
    }
}

/** JUnit's assertTrue has no contract, so it cannot smart-cast; this one does. */
@OptIn(ExperimentalContracts::class)
private fun checkTrue(condition: Boolean) {
    contract { returns() implies condition }
    assertTrue(condition)
}
