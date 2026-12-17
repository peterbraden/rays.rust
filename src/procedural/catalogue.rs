//! # The plant catalogue
//!
//! Every plant `procedural::tree` grows, by its species' name, with what a field guide gives
//! of it: its common and scientific names, its family, where it grows wild (its biogeographic
//! realms, `Realm`, and its native range in words), and how its leaves look (`LeafLook`: their
//! colour, their venation, and their colour in autumn), from which `leaf_material` makes a
//! textured leaf material (`material::leaf::LeafTexture`), as a scene's `{"type": "leaf",
//! "species": ...}` asks.
//!
//! The species added with the catalogue are grown here (`grown`), in Weber and Penn's terms as
//! the first ones are (`tree::species`), each from the published descriptions of the tree's
//! form, crown and leaves: in the main, the Royal Horticultural Society's and Kew's plant
//! profiles, the US Forest Service's "Silvics of North America" (Agriculture Handbook 654,
//! 1990) for the American trees, and Alan Mitchell, "A Field Guide to the Trees of Britain and
//! Northern Europe" (Collins, 1974) for the European ones. Their leaves use the catalogue's
//! outlines (`tree::LeafShape`), larger than life where a species has fewer, larger leaves
//! standing for many, as the first species' do.

use crate::procedural::tree::{level, split, LeafShape, PlantForm, TreeParams};
use serde_json::{json, Value};

/// The biogeographic realms of the world's land, as in David M. Olson et al., "Terrestrial
/// Ecoregions of the World: A New Map of Life on Earth", BioScience 51(11), 933-938, 2001,
/// doi:10.1641/0006-3568(2001)051[0933:TEOTWA]2.0.CO;2 (after Wallace's regions): where a
/// plant is native.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Realm {
    /// North America north of the Mexican tropics, and Greenland.
    Nearctic,
    /// South and Central America, the Caribbean and Mexico's tropics.
    Neotropical,
    /// Europe, North Africa and Asia north of the Himalaya.
    Palearctic,
    /// Africa south of the Sahara, Madagascar and Arabia's south.
    Afrotropical,
    /// South and Southeast Asia: India, Indochina, western Indonesia.
    Indomalayan,
    /// Australia, New Guinea, New Zealand and eastern Indonesia.
    Australasian,
    /// The islands of the Pacific: Polynesia, Micronesia, Fiji.
    Oceanian,
}

impl Realm {
    pub const ALL: [Realm; 7] = [Realm::Nearctic, Realm::Neotropical, Realm::Palearctic, Realm::Afrotropical,
                                 Realm::Indomalayan, Realm::Australasian, Realm::Oceanian];

    pub fn name(self) -> &'static str {
        match self {
            Realm::Nearctic => "nearctic", Realm::Neotropical => "neotropical", Realm::Palearctic => "palearctic",
            Realm::Afrotropical => "afrotropical", Realm::Indomalayan => "indomalayan",
            Realm::Australasian => "australasian", Realm::Oceanian => "oceanian",
        }
    }
}

/// A leaf's venation, as `shared::leaf` draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Veins {
    /// No veins drawn: needles, scales, succulents.
    None,
    /// Pairs of secondary veins off a midrib, at an angle to it, degrees.
    Pinnate { pairs: f64, angle: f64 },
    /// Primary veins from the stalk, the outermost spread so far from the midrib, degrees.
    Palmate { primaries: f64, spread: f64 },
    /// Veins along the leaf, this many across it.
    Parallel { veins: f64 },
    /// Parallel veins off a midrib, this many each side, at an angle to it, degrees, with no
    /// net between them: bananas, gingers, cannas.
    Penniparallel { veins: f64, angle: f64 },
}

/// What colour a leaf turns before it falls (Lee et al., cited by `material::leaf::Leaf`):
/// yellow where only its carotenoids are left, red or purple where it also makes
/// anthocyanins, most in the sun, brown where tannins are what remain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Autumn {
    /// Keeps its leaves green through the year.
    Evergreen,
    Yellow,
    /// Orange in the shade, red in the sun: sugar maples, sumacs.
    Orange,
    /// Red: red maples, rowan, dogwood.
    Red,
    /// Purple and burgundy: sweetgum, white oak.
    Purple,
    /// Brown, the leaves often hanging on dead: oaks, beech.
    Brown,
    /// The rusty orange of deciduous conifers' needles: larch, bald cypress.
    Russet,
}

/// The green of a healthy leaf: how much it reflects and transmits, linear RGB, and how rough
/// its cuticle is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Green {
    pub reflectance: [f64; 3],
    pub transmittance: [f64; 3],
    pub roughness: f64,
}

/// The common greens, from PROSPECT's spectra of leaves (cited by `material::leaf::Leaf`)
/// averaged over each channel: a broad leaf's thin blade transmits about as much as it
/// reflects; a thick, glossy evergreen's less, and it is darker; a pale leaf's hairs or wax
/// (olive, eucalyptus, sagebrush) whiten it; needles transmit little.
pub const BROADLEAF: Green = Green { reflectance: [0.06, 0.14, 0.035], transmittance: [0.05, 0.16, 0.02], roughness: 0.35 };
pub const LIGHT: Green = Green { reflectance: [0.08, 0.17, 0.04], transmittance: [0.07, 0.2, 0.025], roughness: 0.35 };
pub const GLOSSY: Green = Green { reflectance: [0.035, 0.09, 0.025], transmittance: [0.02, 0.07, 0.01], roughness: 0.15 };
pub const GREY_GREEN: Green = Green { reflectance: [0.11, 0.14, 0.09], transmittance: [0.05, 0.09, 0.03], roughness: 0.45 };
pub const NEEDLE: Green = Green { reflectance: [0.04, 0.07, 0.03], transmittance: [0.01, 0.03, 0.005], roughness: 0.3 };
pub const BLUE_NEEDLE: Green = Green { reflectance: [0.06, 0.09, 0.08], transmittance: [0.01, 0.03, 0.01], roughness: 0.35 };
pub const SUCCULENT: Green = Green { reflectance: [0.09, 0.15, 0.07], transmittance: [0.01, 0.02, 0.005], roughness: 0.4 };
pub const STRAW: Green = Green { reflectance: [0.3, 0.27, 0.18], transmittance: [0.1, 0.08, 0.04], roughness: 0.5 };

/// How a species' leaves look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LeafLook {
    pub green: Green,
    pub veins: Veins,
    pub autumn: Autumn,
}

const fn look(green: Green, veins: Veins, autumn: Autumn) -> LeafLook {
    LeafLook { green, veins, autumn }
}

const fn pinnate(pairs: f64, angle: f64) -> Veins { Veins::Pinnate { pairs, angle } }
const fn palmate(primaries: f64, spread: f64) -> Veins { Veins::Palmate { primaries, spread } }
const fn parallel(veins: f64) -> Veins { Veins::Parallel { veins } }
const fn penniparallel(veins: f64, angle: f64) -> Veins { Veins::Penniparallel { veins, angle } }

/// A plant of the catalogue.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// Its name as a species of `procedural::tree`.
    pub species: &'static str,
    pub common: &'static str,
    pub scientific: &'static str,
    pub family: &'static str,
    /// Where it is native.
    pub realms: &'static [Realm],
    /// Its native range, and where it grows there.
    pub region: &'static str,
    pub leaf: LeafLook,
}

use Autumn::*;
use Realm::*;

const fn entry(species: &'static str, common: &'static str, scientific: &'static str, family: &'static str,
               realms: &'static [Realm], region: &'static str, leaf: LeafLook) -> Entry {
    Entry { species, common, scientific, family, realms, region, leaf }
}

/// The catalogue: the first plants (`tree::species`), then those grown here (`grown`).
pub const CATALOGUE: &[Entry] = &[
    // The first species.
    entry("quaking-aspen", "Quaking aspen", "Populus tremuloides", "Salicaceae", &[Nearctic],
          "Across boreal and montane North America, from Alaska and Newfoundland south along the Rockies to Mexico: the most widespread tree of the continent, in clonal stands on burns and slopes.",
          look(LIGHT, pinnate(5., 50.), Yellow)),
    entry("black-tupelo", "Black tupelo", "Nyssa sylvatica", "Nyssaceae", &[Nearctic],
          "Eastern North America, from Maine and Ontario to Florida and eastern Texas: swamps, bottomlands and dry uplands alike.",
          look(GLOSSY, pinnate(6., 50.), Red)),
    entry("california-black-oak", "California black oak", "Quercus kelloggii", "Fagaceae", &[Nearctic],
          "The mountains of California and southwestern Oregon, in mixed conifer forest and oak woodland, 300 to 2,400 m.",
          look(BROADLEAF, pinnate(5., 45.), Brown)),
    entry("weeping-willow", "Weeping willow", "Salix babylonica", "Salicaceae", &[Palearctic],
          "Native to northern China; planted by water across the temperate world.",
          look(LIGHT, pinnate(14., 50.), Yellow)),
    entry("lombardy-poplar", "Lombardy poplar", "Populus nigra 'Italica'", "Salicaceae", &[Palearctic],
          "A columnar clone of the black poplar, found in Lombardy in the 18th century; planted along roads and as windbreaks, never wild.",
          look(BROADLEAF, pinnate(6., 50.), Yellow)),
    entry("balsam-fir", "Balsam fir", "Abies balsamea", "Pinaceae", &[Nearctic],
          "The boreal forest of eastern and central Canada and the northeastern United States, in cool, moist woods.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("palm", "Palm", "Arecaceae", "Arecaceae", &[Neotropical, Afrotropical, Indomalayan, Australasian, Oceanian],
          "A generic feather palm: the tropics and subtropics of every continent.",
          look(BROADLEAF, parallel(12.), Evergreen)),
    entry("shrub", "Shrub", "", "", &[Nearctic, Palearctic],
          "A generic broadleaved shrub of temperate woods and their edges.",
          look(BROADLEAF, pinnate(6., 45.), Yellow)),
    entry("hazel", "Common hazel", "Corylus avellana", "Betulaceae", &[Palearctic],
          "Europe and western Asia, from Ireland to the Urals and the Caucasus: woodland understorey, hedges and coppice.",
          look(BROADLEAF, pinnate(7., 45.), Yellow)),
    entry("hawthorn", "Common hawthorn", "Crataegus monogyna", "Rosaceae", &[Palearctic],
          "Europe, northwest Africa and western Asia: hedgerows, scrub and woodland edges.",
          look(BROADLEAF, pinnate(4., 35.), Red)),
    entry("juniper", "Common juniper", "Juniperus communis", "Cupressaceae", &[Nearctic, Palearctic],
          "Circumpolar, across the cool temperate and boreal northern hemisphere: heath, moor, pine wood and mountain slopes.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),
    entry("scots-pine", "Scots pine", "Pinus sylvestris", "Pinaceae", &[Palearctic],
          "Eurasia from Scotland and Spain to eastern Siberia: the most widespread pine in the world, on poor, sandy and rocky ground.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),
    entry("stone-pine", "Stone pine", "Pinus pinea", "Pinaceae", &[Palearctic],
          "The coasts of the northern Mediterranean, from Portugal to Lebanon: sandy coastal plains and low hills.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("norway-spruce", "Norway spruce", "Picea abies", "Pinaceae", &[Palearctic],
          "Northern and central Europe, from Scandinavia to the Alps and Carpathians, and east into Russia.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("italian-cypress", "Italian cypress", "Cupressus sempervirens", "Cupressaceae", &[Palearctic],
          "The eastern Mediterranean, from Greece and Crete to Iran; planted, in its columnar form, around the Mediterranean.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("cedar-of-lebanon", "Cedar of Lebanon", "Cedrus libani", "Pinaceae", &[Palearctic],
          "The mountains of Lebanon, western Syria and southern Turkey, 1,300 to 3,000 m.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),
    entry("creosote-bush", "Creosote bush", "Larrea tridentata", "Zygophyllaceae", &[Nearctic],
          "The Mojave, Sonoran and Chihuahuan deserts of the southwestern United States and Mexico.",
          look(GLOSSY, pinnate(3., 40.), Evergreen)),
    entry("sagebrush", "Big sagebrush", "Artemisia tridentata", "Asteraceae", &[Nearctic],
          "The Great Basin and intermountain West of North America: cold desert and steppe.",
          look(GREY_GREEN, Veins::None, Evergreen)),
    entry("joshua-tree", "Joshua tree", "Yucca brevifolia", "Asparagaceae", &[Nearctic],
          "The Mojave Desert of California, Nevada, Utah and Arizona, 400 to 1,800 m.",
          look(SUCCULENT, parallel(8.), Evergreen)),
    entry("utah-juniper", "Utah juniper", "Juniperus osteosperma", "Cupressaceae", &[Nearctic],
          "The Great Basin and Colorado Plateau: pinyon-juniper woodland on dry slopes and mesas.",
          look(GREY_GREEN, Veins::None, Evergreen)),
    entry("rabbitbrush", "Rubber rabbitbrush", "Ericameria nauseosa", "Asteraceae", &[Nearctic],
          "Western North America from British Columbia to Mexico: dry plains, disturbed ground and sagebrush steppe.",
          look(GREY_GREEN, Veins::None, Evergreen)),
    entry("saguaro", "Saguaro", "Carnegiea gigantea", "Cactaceae", &[Nearctic],
          "The Sonoran Desert of Arizona, Sonora and a corner of California.",
          look(SUCCULENT, Veins::None, Evergreen)),
    entry("barrel-cactus", "Fishhook barrel cactus", "Ferocactus wislizeni", "Cactaceae", &[Nearctic],
          "The Sonoran and Chihuahuan deserts: gravelly slopes and washes.",
          look(SUCCULENT, Veins::None, Evergreen)),
    entry("prickly-pear", "Prickly pear", "Opuntia engelmannii", "Cactaceae", &[Nearctic],
          "The deserts and dry grasslands of the southwestern United States and northern Mexico.",
          look(SUCCULENT, Veins::None, Evergreen)),
    entry("agave", "Desert agave", "Agave deserti", "Asparagaceae", &[Nearctic],
          "The Sonoran Desert of California, Arizona and Baja California: rocky slopes.",
          look(SUCCULENT, parallel(6.), Evergreen)),
    entry("ocotillo", "Ocotillo", "Fouquieria splendens", "Fouquieriaceae", &[Nearctic],
          "The Sonoran and Chihuahuan deserts: rocky, well-drained slopes.",
          look(BROADLEAF, pinnate(3., 40.), Yellow)),
    entry("silver-birch", "Silver birch", "Betula pendula", "Betulaceae", &[Palearctic],
          "Most of Europe and into Siberia, Central Asia and Turkey: a pioneer of heaths, clearings and burns.",
          look(LIGHT, pinnate(7., 40.), Yellow)),
    entry("european-beech", "European beech", "Fagus sylvatica", "Fagaceae", &[Palearctic],
          "Central and western Europe, from southern England and Sweden to Sicily and the Carpathians: forests on well-drained soils.",
          look(BROADLEAF, pinnate(7., 40.), Brown)),
    entry("english-oak", "English oak", "Quercus robur", "Fagaceae", &[Palearctic],
          "Most of Europe, from Ireland and Spain to the Urals and the Caucasus.",
          look(BROADLEAF, pinnate(5., 50.), Brown)),
    entry("sugar-maple", "Sugar maple", "Acer saccharum", "Sapindaceae", &[Nearctic],
          "Northeastern North America: the hardwood forests of the Great Lakes, New England and southern Quebec.",
          look(BROADLEAF, palmate(5., 65.), Orange)),
    entry("european-larch", "European larch", "Larix decidua", "Pinaceae", &[Palearctic],
          "The mountains of central Europe, the Alps and Carpathians, 1,000 to 2,200 m.",
          look(LIGHT, Veins::None, Russet)),
    entry("grey-alder", "Grey alder", "Alnus incana", "Betulaceae", &[Palearctic, Nearctic],
          "Across the northern hemisphere's cool regions: riversides, wet meadows and mountain streams.",
          look(BROADLEAF, pinnate(10., 40.), Evergreen)),
    entry("mountain-pine", "Mountain pine", "Pinus mugo", "Pinaceae", &[Palearctic],
          "The high mountains of central and southern Europe, the Alps, Carpathians and Balkans: krummholz at the tree line.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("dwarf-birch", "Dwarf birch", "Betula nana", "Betulaceae", &[Palearctic, Nearctic],
          "Arctic and alpine tundra around the pole, and moorland further south.",
          look(BROADLEAF, pinnate(4., 40.), Red)),
    entry("pinyon-pine", "Colorado pinyon", "Pinus edulis", "Pinaceae", &[Nearctic],
          "The Colorado Plateau and southern Rockies: dry mesas and foothills, with Utah juniper.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("ponderosa-pine", "Ponderosa pine", "Pinus ponderosa", "Pinaceae", &[Nearctic],
          "Western North America from British Columbia to Mexico: open, dry montane forests.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("olive", "Olive", "Olea europaea", "Oleaceae", &[Palearctic, Afrotropical],
          "The Mediterranean basin, where it has been grown for six thousand years, and wild in Africa and western Asia.",
          look(GREY_GREEN, pinnate(8., 55.), Evergreen)),
    entry("mesquite", "Honey mesquite", "Prosopis glandulosa", "Fabaceae", &[Nearctic],
          "The southwestern United States and northern Mexico: washes, floodplains and grassland.",
          look(BROADLEAF, pinnate(3., 45.), Yellow)),
    entry("acacia", "Umbrella thorn", "Vachellia tortilis", "Fabaceae", &[Afrotropical, Palearctic],
          "The savannas and semi-deserts of Africa, from the Sahel to South Africa, and Arabia.",
          look(BROADLEAF, pinnate(3., 45.), Evergreen)),
    entry("baobab", "African baobab", "Adansonia digitata", "Malvaceae", &[Afrotropical],
          "The dry savannas of sub-Saharan Africa.",
          look(BROADLEAF, pinnate(9., 55.), Yellow)),
    entry("eucalyptus", "Blue gum", "Eucalyptus globulus", "Myrtaceae", &[Australasian],
          "Southeastern Australia and Tasmania: wet sclerophyll forest; planted across the warm world.",
          look(GREY_GREEN, pinnate(14., 70.), Evergreen)),
    entry("kapok", "Kapok", "Ceiba pentandra", "Malvaceae", &[Neotropical, Afrotropical],
          "Tropical America and West Africa: emergent above the rainforest canopy, and on river banks.",
          look(BROADLEAF, pinnate(9., 55.), Evergreen)),
    entry("tree-fern", "Soft tree fern", "Dicksonia antarctica", "Dicksoniaceae", &[Australasian],
          "Southeastern Australia and Tasmania: wet gullies of temperate rainforest.",
          look(BROADLEAF, pinnate(6., 60.), Evergreen)),
    entry("thornbush", "Thornbush", "Senegalia mellifera", "Fabaceae", &[Afrotropical],
          "The dry savannas and Kalahari of southern and eastern Africa.",
          look(BROADLEAF, pinnate(3., 45.), Evergreen)),
    entry("dipterocarp", "Dipterocarp", "Shorea", "Dipterocarpaceae", &[Indomalayan],
          "The lowland rainforests of Borneo, Sumatra and the Malay Peninsula: the canopy's emergents.",
          look(GLOSSY, pinnate(12., 55.), Evergreen)),
    entry("rain-tree", "Rain tree", "Samanea saman", "Fabaceae", &[Neotropical],
          "Central America and northern South America; planted throughout the tropics for shade.",
          look(BROADLEAF, pinnate(5., 45.), Evergreen)),

    // Temperate broadleaved trees.
    entry("red-maple", "Red maple", "Acer rubrum", "Sapindaceae", &[Nearctic],
          "Eastern North America, from Newfoundland and Minnesota to Florida and Texas: swamps to dry ridges, the most abundant tree of the eastern forest.",
          look(BROADLEAF, palmate(3., 45.), Red)),
    entry("norway-maple", "Norway maple", "Acer platanoides", "Sapindaceae", &[Palearctic],
          "Europe from Norway and France to the Urals and the Caucasus: mixed broadleaved woods.",
          look(BROADLEAF, palmate(5., 70.), Yellow)),
    entry("sycamore-maple", "Sycamore", "Acer pseudoplatanus", "Sapindaceae", &[Palearctic],
          "The mountains of central and southern Europe, from France to Ukraine and the Caucasus; naturalised through northern Europe.",
          look(BROADLEAF, palmate(5., 65.), Yellow)),
    entry("japanese-maple", "Japanese maple", "Acer palmatum", "Sapindaceae", &[Palearctic],
          "Japan, Korea, eastern China and Mongolia: the understorey of mountain forests.",
          look(LIGHT, palmate(7., 80.), Red)),
    entry("oriental-plane", "Oriental plane", "Platanus orientalis", "Platanaceae", &[Palearctic],
          "The Balkans to Iran: river valleys and springs; planted in squares across the Mediterranean and the Middle East.",
          look(BROADLEAF, palmate(5., 65.), Brown)),
    entry("small-leaved-lime", "Small-leaved lime", "Tilia cordata", "Malvaceae", &[Palearctic],
          "Europe from England and Spain to western Siberia and the Caucasus: ancient lowland woods.",
          look(BROADLEAF, palmate(3., 50.), Yellow)),
    entry("white-oak", "White oak", "Quercus alba", "Fagaceae", &[Nearctic],
          "Eastern North America, from Maine and Minnesota to Florida and Texas: dry uplands and slopes.",
          look(BROADLEAF, pinnate(5., 50.), Purple)),
    entry("northern-red-oak", "Northern red oak", "Quercus rubra", "Fagaceae", &[Nearctic],
          "Eastern and central North America, from Nova Scotia to Georgia: well-drained slopes and valleys.",
          look(BROADLEAF, pinnate(5., 50.), Red)),
    entry("cork-oak", "Cork oak", "Quercus suber", "Fagaceae", &[Palearctic],
          "The western Mediterranean: Portugal, Spain, southern France, Italy and northwest Africa; open montado and dehesa.",
          look(GLOSSY, pinnate(6., 45.), Evergreen)),
    entry("holm-oak", "Holm oak", "Quercus ilex", "Fagaceae", &[Palearctic],
          "Around the Mediterranean from Portugal and Morocco to Turkey: evergreen woods and maquis.",
          look(GLOSSY, pinnate(7., 50.), Evergreen)),
    entry("sweet-chestnut", "Sweet chestnut", "Castanea sativa", "Fagaceae", &[Palearctic],
          "Southern Europe and Asia Minor, from Iberia to the Caucasus; long grown in coppice and orchards to the north.",
          look(GLOSSY, pinnate(16., 60.), Yellow)),
    entry("common-ash", "European ash", "Fraxinus excelsior", "Oleaceae", &[Palearctic],
          "Europe from Ireland to the Volga and northern Iran: moist, base-rich woods and valleys.",
          look(BROADLEAF, pinnate(9., 50.), Yellow)),
    entry("rowan", "Rowan", "Sorbus aucuparia", "Rosaceae", &[Palearctic],
          "Europe and western Asia, from Iceland to Siberia, to 2,000 m in the mountains: woods, moors and crags.",
          look(BROADLEAF, pinnate(10., 50.), Red)),
    entry("black-walnut", "Black walnut", "Juglans nigra", "Juglandaceae", &[Nearctic],
          "The eastern and central United States: rich bottomlands and coves.",
          look(BROADLEAF, pinnate(10., 55.), Yellow)),
    entry("american-elm", "American elm", "Ulmus americana", "Ulmaceae", &[Nearctic],
          "Eastern North America, from Saskatchewan and Nova Scotia to Florida and Texas: floodplains and moist uplands.",
          look(BROADLEAF, pinnate(14., 40.), Yellow)),
    entry("hornbeam", "Common hornbeam", "Carpinus betulus", "Betulaceae", &[Palearctic],
          "Europe from southern England and France to Ukraine and the Caucasus: oak-hornbeam woods on clay.",
          look(BROADLEAF, pinnate(13., 38.), Yellow)),
    entry("wild-cherry", "Wild cherry", "Prunus avium", "Rosaceae", &[Palearctic],
          "Europe, northwest Africa and western Asia: woodland edges and hedges.",
          look(BROADLEAF, pinnate(9., 45.), Orange)),
    entry("tulip-tree", "Tulip tree", "Liriodendron tulipifera", "Magnoliaceae", &[Nearctic],
          "Eastern North America, from southern Ontario to Florida: the coves of the Appalachians, where it grows tallest.",
          look(LIGHT, pinnate(6., 50.), Yellow)),
    entry("sweetgum", "American sweetgum", "Liquidambar styraciflua", "Altingiaceae", &[Nearctic, Neotropical],
          "The southeastern United States and the mountains of Mexico and Central America: bottomlands and old fields.",
          look(GLOSSY, palmate(5., 70.), Purple)),
    entry("ginkgo", "Ginkgo", "Ginkgo biloba", "Ginkgoaceae", &[Palearctic],
          "Wild only in a few mountain valleys of southern China; kept in temple gardens for a thousand years and planted in cities everywhere.",
          look(LIGHT, parallel(14.), Yellow)),
    entry("paper-birch", "Paper birch", "Betula papyrifera", "Betulaceae", &[Nearctic],
          "Boreal and northern North America, from Alaska to Labrador: burns, clearings and mixed woods.",
          look(LIGHT, pinnate(8., 40.), Yellow)),
    entry("white-willow", "White willow", "Salix alba", "Salicaceae", &[Palearctic],
          "Europe, western and central Asia and North Africa: riversides, fens and wet meadows.",
          look(GREY_GREEN, pinnate(14., 55.), Yellow)),
    entry("eastern-cottonwood", "Eastern cottonwood", "Populus deltoides", "Salicaceae", &[Nearctic],
          "Eastern and central North America, along rivers on the prairies and floodplains.",
          look(GLOSSY, pinnate(7., 45.), Yellow)),
    entry("southern-magnolia", "Southern magnolia", "Magnolia grandiflora", "Magnoliaceae", &[Nearctic],
          "The coastal plain of the southeastern United States, from North Carolina to Texas.",
          look(GLOSSY, pinnate(11., 60.), Evergreen)),
    entry("northern-catalpa", "Northern catalpa", "Catalpa speciosa", "Bignoniaceae", &[Nearctic],
          "The middle Mississippi valley; planted widely across the eastern United States.",
          look(LIGHT, palmate(5., 60.), Yellow)),
    entry("flowering-dogwood", "Flowering dogwood", "Cornus florida", "Cornaceae", &[Nearctic],
          "Eastern North America, from Maine to Florida and Texas: the understorey of hardwood forests.",
          look(BROADLEAF, pinnate(6., 28.), Red)),
    entry("eastern-redbud", "Eastern redbud", "Cercis canadensis", "Fabaceae", &[Nearctic],
          "Eastern North America from New Jersey and Michigan to Florida and northern Mexico: woodland edges.",
          look(BROADLEAF, palmate(7., 80.), Yellow)),

    // Conifers.
    entry("douglas-fir", "Douglas fir", "Pseudotsuga menziesii", "Pinaceae", &[Nearctic],
          "Western North America, from British Columbia to California and down the Rockies to Mexico.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("giant-sequoia", "Giant sequoia", "Sequoiadendron giganteum", "Cupressaceae", &[Nearctic],
          "About seventy groves on the western slope of the Sierra Nevada, California, 1,400 to 2,000 m.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),
    entry("coast-redwood", "Coast redwood", "Sequoia sempervirens", "Cupressaceae", &[Nearctic],
          "A narrow coastal strip of the fog belt from central California to southwest Oregon.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("western-red-cedar", "Western red cedar", "Thuja plicata", "Cupressaceae", &[Nearctic],
          "The Pacific Northwest, from southeast Alaska to northern California and inland to Idaho and Montana.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("eastern-white-pine", "Eastern white pine", "Pinus strobus", "Pinaceae", &[Nearctic],
          "Northeastern North America, from Newfoundland and Manitoba to the Appalachians of Georgia.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),
    entry("european-yew", "Yew", "Taxus baccata", "Taxaceae", &[Palearctic],
          "Europe, northwest Africa and southwest Asia: the understorey of beech woods and limestone scarps; churchyards.",
          look(GLOSSY, Veins::None, Evergreen)),
    entry("monkey-puzzle", "Monkey puzzle", "Araucaria araucana", "Araucariaceae", &[Neotropical],
          "The Andes of south-central Chile and Argentina and Chile's coastal range, 600 to 1,800 m, often on volcanic slopes.",
          look(GLOSSY, parallel(6.), Evergreen)),
    entry("deodar", "Deodar cedar", "Cedrus deodara", "Pinaceae", &[Palearctic, Indomalayan],
          "The western Himalaya, from Afghanistan to western Nepal, 1,500 to 3,200 m.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),
    entry("japanese-black-pine", "Japanese black pine", "Pinus thunbergii", "Pinaceae", &[Palearctic],
          "The coasts of Japan and South Korea: cliffs, dunes and windswept shores.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("bald-cypress", "Bald cypress", "Taxodium distichum", "Cupressaceae", &[Nearctic],
          "The swamps and riversides of the southeastern United States, the Mississippi valley and the Gulf coast.",
          look(LIGHT, Veins::None, Russet)),
    entry("sitka-spruce", "Sitka spruce", "Picea sitchensis", "Pinaceae", &[Nearctic],
          "The Pacific coast of North America from Kodiak Island in Alaska to northern California: the fog belt's rainforest.",
          look(BLUE_NEEDLE, Veins::None, Evergreen)),

    // Palms and other tropical and subtropical trees.
    entry("coconut-palm", "Coconut palm", "Cocos nucifera", "Arecaceae", &[Indomalayan, Australasian, Oceanian, Neotropical, Afrotropical],
          "Tropical coasts the world over, spread by its floating seeds and by people from its home in the islands of the Indo-Pacific.",
          look(LIGHT, parallel(10.), Evergreen)),
    entry("date-palm", "Date palm", "Phoenix dactylifera", "Arecaceae", &[Palearctic, Afrotropical],
          "The oases of North Africa and the Middle East, from Morocco to Pakistan; grown there for at least seven thousand years.",
          look(GREY_GREEN, parallel(8.), Evergreen)),
    entry("banana", "Banana", "Musa acuminata", "Musaceae", &[Indomalayan, Australasian],
          "Southeast Asia and New Guinea, where it was first grown; now through the wet tropics.",
          look(LIGHT, penniparallel(180., 74.), Evergreen)),
    entry("moso-bamboo", "Moso bamboo", "Phyllostachys edulis", "Poaceae", &[Palearctic, Indomalayan],
          "Subtropical China, south of the Yangtze, and Taiwan; planted in Japan: dense groves on hills.",
          look(LIGHT, parallel(7.), Evergreen)),
    entry("dragon-blood-tree", "Socotra dragon tree", "Dracaena cinnabari", "Asparagaceae", &[Afrotropical],
          "Only the granite and limestone highlands of Socotra, an island in the Arabian Sea.",
          look(GREY_GREEN, parallel(9.), Evergreen)),
    entry("grass-tree", "Grass tree", "Xanthorrhoea australis", "Asphodelaceae", &[Australasian],
          "Southeastern Australia and Tasmania: heath and dry sclerophyll forest, regrowing after fire.",
          look(GREY_GREEN, Veins::None, Evergreen)),
    entry("quiver-tree", "Quiver tree", "Aloidendron dichotomum", "Asphodelaceae", &[Afrotropical],
          "The Namaqualand and southern Namibia: rocky desert slopes.",
          look(SUCCULENT, parallel(6.), Evergreen)),
    entry("banyan", "Banyan", "Ficus benghalensis", "Moraceae", &[Indomalayan],
          "The Indian subcontinent: monsoon forest and village squares, its aerial roots growing into new trunks.",
          look(GLOSSY, pinnate(6., 50.), Evergreen)),
    entry("mango", "Mango", "Mangifera indica", "Anacardiaceae", &[Indomalayan],
          "The foothills of the Himalaya, Myanmar and northeast India, where it was first grown; now throughout the tropics.",
          look(GLOSSY, pinnate(20., 60.), Evergreen)),
    entry("jacaranda", "Jacaranda", "Jacaranda mimosifolia", "Bignoniaceae", &[Neotropical],
          "The dry valleys of Bolivia and northwestern Argentina; planted for its flowers in warm cities everywhere.",
          look(BROADLEAF, pinnate(4., 45.), Evergreen)),
    entry("flame-tree", "Flamboyant", "Delonix regia", "Fabaceae", &[Afrotropical],
          "The dry deciduous forest of western Madagascar, where it is endangered; planted through the tropics.",
          look(LIGHT, pinnate(4., 45.), Evergreen)),
    entry("teak", "Teak", "Tectona grandis", "Lamiaceae", &[Indomalayan],
          "The monsoon forests of India, Myanmar, Thailand and Laos.",
          look(BROADLEAF, pinnate(9., 55.), Brown)),
    entry("pohutukawa", "Pōhutukawa", "Metrosideros excelsa", "Myrtaceae", &[Australasian],
          "The coasts of the north of New Zealand's North Island: cliffs and shores.",
          look(GLOSSY, pinnate(10., 55.), Evergreen)),
    entry("kauri", "Kauri", "Agathis australis", "Araucariaceae", &[Australasian],
          "The northern North Island of New Zealand, north of latitude 38° south: lowland forest.",
          look(GLOSSY, parallel(9.), Evergreen)),
    entry("river-red-gum", "River red gum", "Eucalyptus camaldulensis", "Myrtaceae", &[Australasian],
          "Along the watercourses of inland Australia: the most widespread eucalypt of the continent.",
          look(GREY_GREEN, pinnate(16., 70.), Evergreen)),

    // The Pacific's islands: their own, and the canoe plants Polynesian voyagers carried.
    entry("breadfruit", "Breadfruit", "Artocarpus altilis", "Moraceae", &[Oceanian, Indomalayan, Australasian],
          "New Guinea and the Moluccas, carried by voyagers across Polynesia to Hawaiʻi and Tahiti: a staple of the islands' villages.",
          look(GLOSSY, pinnate(8., 50.), Evergreen)),
    entry("pandanus", "Hala", "Pandanus tectorius", "Pandanaceae", &[Oceanian, Australasian, Indomalayan],
          "Pacific shores from the Philippines and northern Australia to Hawaiʻi: strand and coastal forest, propped on stilt roots.",
          look(GLOSSY, parallel(9.), Evergreen)),
    entry("ohia-lehua", "ʻŌhiʻa lehua", "Metrosideros polymorpha", "Myrtaceae", &[Oceanian],
          "Only the Hawaiian islands, from new lava flows at the coast to the bogs and treeline of the volcanoes: the islands' commonest tree.",
          look(GREY_GREEN, pinnate(8., 55.), Evergreen)),
    entry("koa", "Koa", "Acacia koa", "Fabaceae", &[Oceanian],
          "Only the Hawaiian islands: the wet and mesic montane forests of the volcanoes' flanks, between 600 and 2,000 metres.",
          look(GREY_GREEN, parallel(5.), Evergreen)),
    entry("sea-hibiscus", "Hau", "Hibiscus tiliaceus", "Malvaceae", &[Oceanian, Indomalayan, Australasian],
          "Tropical coasts of the Indian Ocean and the Pacific: thickets at the back of beaches, along streams and estuaries.",
          look(BROADLEAF, palmate(7., 120.), Evergreen)),

    // Shrubs.
    entry("rhododendron", "Pontic rhododendron", "Rhododendron ponticum", "Ericaceae", &[Palearctic],
          "The Black Sea's coasts, the Caucasus and Iberia: the understorey of humid forests; naturalised in Britain and Ireland.",
          look(GLOSSY, pinnate(12., 55.), Evergreen)),
    entry("holly", "Common holly", "Ilex aquifolium", "Aquifoliaceae", &[Palearctic],
          "Western and southern Europe, northwest Africa and southwest Asia: the understorey of oak and beech woods.",
          look(GLOSSY, pinnate(6., 50.), Evergreen)),
    entry("box", "Common box", "Buxus sempervirens", "Buxaceae", &[Palearctic],
          "Western and southern Europe to northwest Africa and Turkey: limestone scrub and woods.",
          look(GLOSSY, pinnate(5., 50.), Evergreen)),
    entry("common-lilac", "Common lilac", "Syringa vulgaris", "Oleaceae", &[Palearctic],
          "The rocky hills of the Balkan Peninsula; planted in gardens across the temperate world.",
          look(BROADLEAF, pinnate(5., 40.), Evergreen)),
    entry("elder", "Elder", "Sambucus nigra", "Adoxaceae", &[Palearctic],
          "Europe, northwest Africa and southwest Asia: hedges, woodland edges and waste ground.",
          look(BROADLEAF, pinnate(7., 45.), Yellow)),
    entry("gorse", "Common gorse", "Ulex europaeus", "Fabaceae", &[Palearctic],
          "Western Europe, from Britain and Ireland to Spain: heath, coastal cliffs and rough grassland.",
          look(NEEDLE, Veins::None, Evergreen)),
    entry("oleander", "Oleander", "Nerium oleander", "Apocynaceae", &[Palearctic, Indomalayan],
          "From Morocco and Portugal across the Mediterranean to southern China: gravelly stream beds.",
          look(GLOSSY, pinnate(30., 75.), Evergreen)),
    entry("bay-laurel", "Bay laurel", "Laurus nobilis", "Lauraceae", &[Palearctic],
          "The Mediterranean: the laurel forests' last remnants and humid gorges.",
          look(GLOSSY, pinnate(9., 50.), Evergreen)),
    entry("manzanita", "Bigberry manzanita", "Arctostaphylos glauca", "Ericaceae", &[Nearctic],
          "The chaparral of California and Baja California: dry slopes, regrowing from seed after fire.",
          look(GREY_GREEN, pinnate(5., 45.), Evergreen)),
    entry("smooth-sumac", "Smooth sumac", "Rhus glabra", "Anacardiaceae", &[Nearctic],
          "Across the United States and southern Canada: prairie edges, old fields and roadsides.",
          look(BROADLEAF, pinnate(12., 55.), Orange)),
    entry("coffee", "Arabica coffee", "Coffea arabica", "Rubiaceae", &[Afrotropical],
          "The montane forests of southwest Ethiopia and the Boma Plateau of South Sudan, 1,000 to 2,000 m.",
          look(GLOSSY, pinnate(9., 55.), Evergreen)),
    entry("king-protea", "King protea", "Protea cynaroides", "Proteaceae", &[Afrotropical],
          "The fynbos of South Africa's Western and Eastern Cape.",
          look(GREY_GREEN, pinnate(6., 40.), Evergreen)),
];

/// The catalogue's entry for `species`.
pub fn entry_for(species: &str) -> Option<&'static Entry> {
    CATALOGUE.iter().find(|e| e.species == species)
}

/// A leaf's colour as its reflectance and transmittance, linear RGB.
pub type LeafColour = [[f64; 3]; 2];

/// Linear RGB of a leaf's autumn colour (reflectance, transmittance), shaded and sunlit, for
/// `Autumn`: yellow from carotenoids, orange and red as anthocyanins are added, most in the
/// sun, purple where they are many, brown and russet where tannins are left.
pub fn autumn_colours(a: Autumn) -> Option<(LeafColour, LeafColour)> {
    let yellow = [[0.45, 0.36, 0.04], [0.35, 0.28, 0.02]];
    let orange = [[0.5, 0.22, 0.03], [0.4, 0.14, 0.01]];
    let red = [[0.42, 0.06, 0.035], [0.3, 0.025, 0.015]];
    let purple = [[0.22, 0.04, 0.07], [0.12, 0.015, 0.03]];
    let brown = [[0.3, 0.17, 0.06], [0.12, 0.06, 0.015]];
    let russet = [[0.45, 0.2, 0.05], [0.25, 0.1, 0.02]];
    Some(match a {
        Evergreen => return None,
        Yellow => (yellow, yellow),
        Orange => (orange, red),
        Red => (orange, red),
        Purple => (red, purple),
        Brown => (brown, [[0.36, 0.2, 0.06], [0.16, 0.08, 0.02]]),
        Russet => (russet, russet),
    })
}

/// A leaf material for `species`, as the catalogue says it looks: its green, its autumn
/// colours, and its venation as a texture (`material::leaf::LeafTexture`).
pub fn leaf_material(species: &str) -> Option<Value> {
    let e = entry_for(species)?;
    let g = &e.leaf.green;
    let mut m = json!({"type": "leaf", "reflectance": g.reflectance, "transmittance": g.transmittance, "roughness": g.roughness});
    if let Some(([r, t], [rs, ts])) = autumn_colours(e.leaf.autumn) {
        m["autumn"] = json!({"reflectance": r, "transmittance": t});
        m["autumn_sun"] = json!({"reflectance": rs, "transmittance": ts});
    }
    // Leaves of parallel veins (grasses, palms, bananas: monocots) dry to a pale, greyish
    // straw, with little of the tannins that brown a broad leaf.
    if matches!(e.leaf.veins, Veins::Parallel { .. } | Veins::Penniparallel { .. }) {
        m["dead"] = json!({"reflectance": [0.27, 0.21, 0.13], "transmittance": [0.08, 0.05, 0.02]});
    }
    let texture = match e.leaf.veins {
        Veins::None => None,
        Veins::Pinnate { pairs, angle } => Some(json!({"veins": "pinnate", "count": pairs, "angle": angle})),
        Veins::Palmate { primaries, spread } => Some(json!({"veins": "palmate", "count": primaries, "angle": spread})),
        Veins::Parallel { veins } => Some(json!({"veins": "parallel", "count": veins})),
        Veins::Penniparallel { veins, angle } => Some(json!({"veins": "penniparallel", "count": veins, "angle": angle, "width": 0.012})),
    };
    if let Some(t) = texture {
        m["texture"] = t;
    }
    Some(m)
}

/// The first species (`tree::species`) with their leaves' own outlines, which they were
/// written without (each leaf was an oval): the shape, its lobes or leaflet pairs, and its
/// width as a fraction of its length where the oval's doesn't suit it. Their leaves are many,
/// so their outlines are simple ones (twice the oval's triangles) but for a few with fewer
/// leaves (the sugar maple's, the baobab's, the tree fern's fronds).
pub fn outlined(name: &str, p: TreeParams) -> TreeParams {
    use LeafShape::*;
    if p.leaf_shape != Oval {
        return p;
    }
    let (shape, lobes, width) = match name {
        "quaking-aspen" | "dwarf-birch" => (Orbicular, 0, None),
        "black-tupelo" | "thornbush" => (Obovate, 0, None),
        // Leaflets of compound leaves, many: drawn alone, as they were.
        "mesquite" | "acacia" | "rain-tree" => (Elliptic, 0, None),
        "kapok" => (Lanceolate, 0, Some(0.3)),
        // Lobed leaves, but many of them: their overall form, which is what shows from
        // further than a few metres (`"leaf_shape": "lobed"` draws their lobes, at four times
        // the triangles).
        "california-black-oak" | "english-oak" | "hawthorn" => (Obovate, 0, None),
        "weeping-willow" | "olive" | "eucalyptus" => (Lanceolate, 0, None),
        "lombardy-poplar" | "silver-birch" => (Deltoid, 0, None),
        "hazel" => (Orbicular, 0, None),
        "grey-alder" => (Ovate, 0, None),
        "european-beech" | "dipterocarp" | "shrub" => (Elliptic, 0, None),
        "sugar-maple" => (Palmate, 5, Some(1.1)),
        // Digitate leaves, leaflets spread from the stalk's end.
        "baobab" => (Digitate, 5, Some(0.4)),
        // Its fronds, as many pairs of pinnae as drawn.
        "tree-fern" => (Pinnate, 10, None),
        _ => return p,
    };
    TreeParams { leaf_shape: shape, leaf_lobes: lobes, leaf_scale_x: width.unwrap_or(p.leaf_scale_x), leaf_fold: 0.1, leaf_curl: -0.08, ..p }
}

/// A species of the catalogue's own, after the first ones (`tree::species`).
pub fn grown(name: &str) -> Option<TreeParams> {
    let d = TreeParams::default();
    let tip = level(45., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.);
    // Leaves in pairs either side of their twig: maples, ash, dogwood, lilac, coffee.
    let opposite = level(50., 10., -180., 20., 0., 0., 0., 1., 1, 0., 0., 0.);
    let broad = |shape: LeafShape| TreeParams { leaf_shape: shape, leaf_fold: 0.12, leaf_curl: -0.12, ..d.clone() };
    let p = match name {
        // A large maple of wet ground and dry: a narrow oval crown, smaller three-lobed leaves.
        "red-maple" => TreeParams {
            shape: 7, base_size: 0.2, scale: 18., scale_v: 4., levels: 3,
            ratio: 0.016, ratio_power: 1.3, flare: 0.6,
            leaves: 26., leaf_scale: 0.2, leaf_scale_x: 1., leaf_lobes: 3, attraction_up: 0.7,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 25.),
                split(level(45., -20., -180., 30., 35., 0.45, 0.1, 1., 6, -10., 0., 50.), 0.1, 20., 10.),
                level(40., 10., -180., 30., 30., 0.5, 0.1, 1., 4, 0., 0., 40.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // A dense, rounded crown on a short trunk; broad five-lobed leaves.
        "norway-maple" => TreeParams {
            shape: 1, base_size: 0.2, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.018, ratio_power: 1.3, flare: 0.7,
            leaves: 26., leaf_scale: 0.28, leaf_scale_x: 1.25, leaf_lobes: 5, attraction_up: 0.6,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                split(level(55., -20., -180., 30., 35., 0.5, 0.1, 1., 6, -15., 0., 50.), 0.12, 22., 10.),
                level(40., 10., -180., 30., 32., 0.5, 0.1, 1., 4, 0., 0., 40.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // A broad dome, a large tree of exposed places; big five-lobed leaves.
        "sycamore-maple" => TreeParams {
            shape: 1, base_size: 0.18, scale: 25., scale_v: 5., levels: 3,
            ratio: 0.02, ratio_power: 1.35, lobes: 3, lobe_depth: 0.05, flare: 0.8,
            leaves: 53.8, leaf_scale: 0.334, leaf_scale_x: 1.15, leaf_lobes: 5, attraction_up: 0.5, wander: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.15, 25., 10.),
                split(level(55., -20., -180., 30., 30., 0.6, 0.1, 1., 8, -10., 10., 60.), 0.15, 20., 10.),
                level(40., 10., -180., 30., 30., 0.45, 0.1, 1., 4, 0., 0., 40.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // A small tree, several stems from the base, layered and spreading; small, deeply
        // seven-lobed leaves.
        "japanese-maple" => TreeParams {
            shape: 2, base_size: 0.08, scale: 6., scale_v: 1.5, levels: 3,
            ratio: 0.016, ratio_power: 1.3, flare: 0.3, base_splits: 3,
            leaves: 43.3, leaf_scale: 0.122, leaf_scale_x: 1.05, leaf_lobes: 7, attraction_up: 0.1, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 6, 0., 0., 40.), 0.1, 25., 10.),
                level(70., -20., -180., 30., 25., 0.6, 0.15, 1., 6, -10., 20., 50.),
                level(55., 10., -180., 30., 25., 0.45, 0.1, 1., 3, 0., 0., 30.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // Huge and wide-spreading, its trunk often dividing low into massive limbs; large,
        // deeply lobed leaves.
        "oriental-plane" => TreeParams {
            shape: 1, base_size: 0.12, scale: 28., scale_v: 5., levels: 3,
            ratio: 0.03, ratio_power: 1.4, lobes: 5, lobe_depth: 0.12, flare: 1.,
            base_splits: 2, leaves: 36.6, leaf_scale: 0.51, leaf_scale_x: 1.15, leaf_lobes: 5, attraction_up: 0.4, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 0.95, 8, 0., 0., 40.), 0.3, 30., 10.),
                split(level(60., -20., 137.5, 40., 30., 0.55, 0.15, 1., 10, 15., -20., 80.), 0.2, 20., 10.),
                level(45., 15., 137.5, 30., 35., 0.35, 0.1, 1., 4, 0., 0., 50.),
                tip.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // A tall, dense dome of a crown; small heart-shaped leaves, many.
        "small-leaved-lime" => TreeParams {
            shape: 1, base_size: 0.15, scale: 24., scale_v: 4., levels: 3,
            ratio: 0.017, ratio_power: 1.3, lobes: 3, lobe_depth: 0.06, flare: 1.,
            leaves: 54.1, leaf_scale: 0.163, leaf_scale_x: 0.95, attraction_up: 0.3,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                split(level(60., -25., 137.5, 30., 45., 0.45, 0.1, 1., 6, 0., -20., 50.), 0.1, 20., 10.),
                level(45., 10., -180., 30., 35., 0.45, 0.1, 1., 4, 10., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Cordate)
        },
        // Massive and wide-spreading in the open, its limbs nearly level; round-lobed leaves.
        "white-oak" => TreeParams {
            shape: 2, base_size: 0.15, scale: 24., scale_v: 4., levels: 3,
            ratio: 0.026, ratio_power: 1.4, lobes: 5, lobe_depth: 0.1, flare: 1.,
            base_splits: 2, leaves: 26., leaf_scale: 0.42, leaf_scale_x: 0.62, leaf_lobes: 4, attraction_up: 0.3,
            wander: 0.08, branch_loss: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 0.95, 8, 0., 0., 50.), 0.25, 30., 10.),
                split(level(65., -20., 137.5, 40., 30., 0.6, 0.15, 1., 10, 10., -25., 90.), 0.2, 20., 10.),
                split(level(45., 15., 137.5, 30., 40., 0.3, 0.1, 1., 4, 0., 0., 60.), 0.1, 15., 10.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lobed)
        },
        // A straight trunk and a rounded crown; leaves of pointed, bristle-tipped lobes.
        "northern-red-oak" => TreeParams {
            shape: 1, base_size: 0.25, scale: 25., scale_v: 4., levels: 3,
            ratio: 0.02, ratio_power: 1.35, lobes: 4, lobe_depth: 0.08, flare: 0.9,
            leaves: 30., leaf_scale: 0.3, leaf_scale_x: 0.7, leaf_lobes: 4, attraction_up: 0.5, wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 25.), 0.12, 25., 10.),
                split(level(55., -20., 137.5, 40., 30., 0.6, 0.12, 1., 8, 0., -15., 70.), 0.15, 20., 10.),
                level(45., 15., 137.5, 30., 40., 0.35, 0.1, 1., 4, 0., 0., 50.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lobed)
        },
        // Short, its trunk thick with cork and its limbs twisting into a broad, irregular
        // crown; small, leathery, evergreen leaves.
        "cork-oak" => TreeParams {
            shape: 2, base_size: 0.15, scale: 12., scale_v: 3., levels: 3,
            ratio: 0.04, ratio_power: 1.5, lobes: 6, lobe_depth: 0.12, flare: 0.8,
            base_splits: 2, leaves: 139., leaf_scale: 0.135, leaf_scale_x: 0.55, attraction_up: 0.6,
            wander: 0.12, roughness: 0.25, lean_v: 8., branch_loss: 0.1,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 0.95, 8, 0., 0., 60.), 0.35, 35., 15.),
                split(level(55., -20., 137.5, 40., 18., 0.8, 0.15, 1., 8, 20., -20., 100.), 0.25, 25., 10.),
                level(50., 15., 137.5, 30., 40., 0.3, 0.1, 1., 3, 0., 0., 60.),
                tip.clone(),
            ],
            ..broad(LeafShape::Ovate)
        },
        // A dense, rounded evergreen; small, dark, leathery leaves, grey and felted beneath.
        "holm-oak" => TreeParams {
            shape: 1, base_size: 0.12, scale: 15., scale_v: 3., levels: 3,
            ratio: 0.024, ratio_power: 1.4, lobes: 4, lobe_depth: 0.08, flare: 0.8,
            base_splits: 2, leaves: 82.4, leaf_scale: 0.16, leaf_scale_x: 0.5, attraction_up: 0.4, wander: 0.07,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 40.), 0.25, 30., 10.),
                split(level(55., -20., 137.5, 40., 30., 0.6, 0.12, 1., 8, 0., -15., 70.), 0.15, 20., 10.),
                level(45., 15., 137.5, 30., 45., 0.35, 0.1, 1., 3, 0., 0., 50.),
                tip.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // A broad crown on a stout trunk whose bark twists in a spiral; long, lance-shaped,
        // saw-toothed leaves.
        "sweet-chestnut" => TreeParams {
            shape: 1, base_size: 0.2, scale: 25., scale_v: 5., levels: 3,
            ratio: 0.028, ratio_power: 1.4, lobes: 7, lobe_depth: 0.1, flare: 1.,
            leaves: 111., leaf_scale: 0.371, leaf_scale_x: 0.28, attraction_up: 0.5, wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.2, 25., 10.),
                split(level(55., -20., 137.5, 40., 30., 0.6, 0.12, 1., 8, 5., -15., 70.), 0.15, 20., 10.),
                level(45., 15., 137.5, 30., 35., 0.35, 0.1, 1., 4, 0., 0., 50.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // Tall, its crown open and domed, branches sweeping up at their ends; compound
        // leaves of eleven leaflets, opposite.
        "common-ash" => TreeParams {
            shape: 7, base_size: 0.3, scale: 26., scale_v: 5., levels: 3,
            ratio: 0.017, ratio_power: 1.3, flare: 0.7,
            leaves: 22.1, leaf_scale: 0.55, leaf_scale_x: 0.3, leaf_lobes: 5, leaf_bend: 0.5, attraction_up: 1.2,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                split(level(50., -20., -180., 30., 26., 0.5, 0.1, 1., 6, -20., 30., 40.), 0.1, 20., 10.),
                level(40., 10., -180., 30., 18., 0.5, 0.1, 1., 4, 0., 0., 40.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // A small tree with an open, ovoid crown of ascending branches; compound leaves of
        // fifteen leaflets.
        "rowan" => TreeParams {
            shape: 7, base_size: 0.25, scale: 10., scale_v: 2., levels: 3,
            ratio: 0.016, ratio_power: 1.3, flare: 0.5,
            leaves: 10., leaf_scale: 0.32, leaf_scale_x: 0.3, leaf_lobes: 7, leaf_bend: 0.5, attraction_up: 0.9,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 25.), 0.1, 20., 10.),
                level(40., -15., 137.5, 30., 24., 0.5, 0.1, 1., 5, -10., 0., 40.),
                level(40., 10., 137.5, 30., 14., 0.45, 0.1, 1., 3, 0., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // A straight trunk under an open, rounded crown; long compound leaves of many
        // leaflets.
        "black-walnut" => TreeParams {
            shape: 1, base_size: 0.3, scale: 25., scale_v: 5., levels: 3,
            ratio: 0.02, ratio_power: 1.35, lobes: 4, lobe_depth: 0.06, flare: 0.8,
            leaves: 28.4, leaf_scale: 0.607, leaf_scale_x: 0.28, leaf_lobes: 8, leaf_bend: 0.5, attraction_up: 0.4,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 25.),
                split(level(55., -20., 137.5, 40., 26., 0.6, 0.12, 1., 8, 0., -10., 60.), 0.15, 20., 10.),
                level(45., 15., 137.5, 30., 18., 0.4, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // The vase: a trunk dividing into a few great limbs that rise, spread and arch over at
        // their tips; small, lopsided, doubly toothed leaves.
        "american-elm" => TreeParams {
            shape: 6, base_size: 0.2, scale: 25., scale_v: 4., levels: 3,
            ratio: 0.02, ratio_power: 1.3, lobes: 5, lobe_depth: 0.1, flare: 1.2,
            leaves: 223., leaf_scale: 0.21, leaf_scale_x: 0.5, attraction_up: -0.8, wander: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.), 0.6, 18., 5.),
                split(level(25., 10., 137.5, 40., 18., 0.8, 0.1, 1., 10, 30., -20., 40.), 0.15, 15., 10.),
                level(55., 15., -180., 30., 40., 0.45, 0.1, 1., 5, 30., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Ovate)
        },
        // An oval crown on a fluted, sinewy grey trunk; small, pleated leaves with many
        // straight veins.
        "hornbeam" => TreeParams {
            shape: 7, base_size: 0.15, scale: 18., scale_v: 4., levels: 3,
            ratio: 0.018, ratio_power: 1.3, lobes: 7, lobe_depth: 0.16, flare: 0.8,
            leaves: 99.8, leaf_scale: 0.137, leaf_scale_x: 0.5, attraction_up: 0.4, wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 25.), 0.15, 20., 10.),
                split(level(45., -20., 137.5, 30., 35., 0.5, 0.1, 1., 6, 0., 0., 50.), 0.1, 20., 10.),
                level(45., 10., -180., 30., 30., 0.45, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            leaf_fold: 0.2,
            ..broad(LeafShape::Ovate)
        },
        // A straight trunk ringed with glossy red-brown bark, whorled branches in an oval crown;
        // drooping, toothed leaves.
        "wild-cherry" => TreeParams {
            shape: 7, base_size: 0.3, scale: 18., scale_v: 4., levels: 3,
            ratio: 0.017, ratio_power: 1.3, flare: 0.6,
            leaves: 49.6, leaf_scale: 0.17, leaf_scale_x: 0.45, attraction_up: 0.4,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 15.),
                level(50., -15., 137.5, 30., 30., 0.4, 0.1, 1., 6, -15., 0., 40.),
                level(45., 10., 137.5, 30., 28., 0.5, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            leaf_curl: -0.25,
            ..broad(LeafShape::Obovate)
        },
        // Tall and straight, its narrow crown high on a long, clear trunk; four-lobed leaves
        // cut square across the top.
        "tulip-tree" => TreeParams {
            shape: 4, base_size: 0.4, scale: 35., scale_v: 6., levels: 3,
            ratio: 0.015, ratio_power: 1.3, flare: 0.8,
            leaves: 22., leaf_scale: 0.24, leaf_scale_x: 1.1, leaf_lobes: 4, attraction_up: 0.6,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 10.),
                level(55., -15., 137.5, 30., 40., 0.3, 0.08, 1., 6, -10., 0., 40.),
                level(45., 10., 137.5, 30., 28., 0.5, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // Pyramidal when young, rounding with age; glossy star-shaped leaves of five pointed
        // lobes.
        "sweetgum" => TreeParams {
            shape: 7, base_size: 0.25, scale: 24., scale_v: 4., levels: 3,
            ratio: 0.017, ratio_power: 1.3, flare: 0.7,
            leaves: 26., leaf_scale: 0.2, leaf_scale_x: 1.15, leaf_lobes: 5, attraction_up: 0.4,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 10.),
                level(65., -15., 137.5, 30., 45., 0.35, 0.08, 1., 6, 0., 0., 40.),
                level(45., 10., 137.5, 30., 28., 0.45, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Palmate)
        },
        // Sparse and irregular, its branches rising at a steep angle, set with short spurs
        // carrying fans of leaves.
        "ginkgo" => TreeParams {
            shape: 7, base_size: 0.25, scale: 20., scale_v: 5., levels: 3,
            ratio: 0.016, ratio_power: 1.3, flare: 0.6,
            leaves: 75.9, leaf_scale: 0.1, leaf_scale_x: 1.25, attraction_up: 1., wander: 0.05, branch_loss: 0.2,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                level(40., -15., 137.5, 50., 24., 0.4, 0.15, 1., 6, -5., 0., 40.),
                level(55., 15., 137.5, 40., 20., 0.3, 0.15, 1., 3, 0., 0., 30.),
                level(60., 20., 137.5, 40., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Fan)
        },
        // Like the silver birch but less weeping, its bark peeling in white papery sheets;
        // ovate, toothed leaves.
        "paper-birch" => TreeParams {
            shape: 7, base_size: 0.3, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.014, ratio_power: 1.3, flare: 0.5,
            leaves: 30., leaf_scale: 0.15, leaf_scale_x: 0.65, attraction_up: 0.1, wander: 0.04,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                level(45., -15., 137.5, 30., 40., 0.38, 0.05, 1., 6, -15., 0., 40.),
                level(40., 10., 137.5, 30., 28., 0.55, 0.1, 1., 4, 30., 0., 50.),
                tip.clone(),
            ],
            ..broad(LeafShape::Ovate)
        },
        // A broad crown of ascending branches, silvery from afar; narrow leaves, silky white
        // beneath.
        "white-willow" => TreeParams {
            shape: 7, base_size: 0.1, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.022, ratio_power: 1.4, lobes: 6, lobe_depth: 0.1, flare: 0.8,
            base_splits: 2, leaves: 104., leaf_scale: 0.3, leaf_scale_x: 0.18, attraction_up: 1.2, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.2, 20., 10.),
                split(level(35., 10., 137.5, 40., 30., 0.6, 0.12, 1., 8, 0., 0., 50.), 0.15, 15., 10.),
                level(35., 10., 137.5, 30., 35., 0.45, 0.1, 1., 4, 0., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A massive trunk dividing into great spreading limbs; triangular, coarsely toothed
        // leaves on flattened stalks that tremble.
        "eastern-cottonwood" => TreeParams {
            shape: 2, base_size: 0.2, scale: 30., scale_v: 5., levels: 3,
            ratio: 0.025, ratio_power: 1.4, lobes: 6, lobe_depth: 0.1, flare: 1.,
            base_splits: 2, leaves: 149., leaf_scale: 0.256, leaf_scale_x: 1., attraction_up: 0.6, wander: 0.07,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.25, 25., 10.),
                split(level(45., -15., 137.5, 40., 28., 0.65, 0.12, 1., 8, 10., -10., 60.), 0.15, 20., 10.),
                level(45., 15., 137.5, 30., 35., 0.4, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Deltoid)
        },
        // A dense, pyramidal evergreen to the ground; big, stiff, glossy leaves, rusty
        // beneath.
        "southern-magnolia" => TreeParams {
            shape: 0, base_size: 0.05, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.02, ratio_power: 1.35, flare: 0.6,
            leaves: 31.8, leaf_scale: 0.3, leaf_scale_x: 0.42, leaf_bend: 0.2, attraction_up: 0.6,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 10.),
                level(60., -15., 137.5, 30., 50., 0.35, 0.08, 1., 6, 10., 0., 40.),
                level(45., 10., 137.5, 30., 14., 0.4, 0.1, 1., 3, 0., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // An irregular, open crown of a few crooked branches; very large heart-shaped leaves.
        "northern-catalpa" => TreeParams {
            shape: 2, base_size: 0.25, scale: 16., scale_v: 3., levels: 3,
            ratio: 0.022, ratio_power: 1.35, flare: 0.7,
            leaves: 30.5, leaf_scale: 0.38, leaf_scale_x: 0.85, leaf_bend: 0.4, attraction_up: 0.6, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.2, 25., 10.),
                split(level(50., -15., 137.5, 40., 20., 0.55, 0.12, 1., 6, 10., 0., 60.), 0.2, 20., 10.),
                level(45., 15., 120., 30., 14., 0.4, 0.1, 1., 3, 0., 0., 30.),
                level(60., 15., 120., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Cordate)
        },
        // A small understorey tree, its crown flat-topped and layered; leaves with veins
        // curving round to the tip.
        "flowering-dogwood" => TreeParams {
            shape: 2, base_size: 0.15, scale: 7., scale_v: 1.5, levels: 3,
            ratio: 0.017, ratio_power: 1.3, flare: 0.4, base_splits: 2,
            leaves: 87., leaf_scale: 0.13, leaf_scale_x: 0.55, attraction_up: 0.1, wander: 0.07,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 30.), 0.15, 25., 10.),
                level(65., -15., -180., 30., 20., 0.6, 0.12, 1., 6, -10., 20., 40.),
                level(55., 10., -180., 30., 20., 0.4, 0.1, 1., 3, 0., 0., 30.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Ovate)
        },
        // A small, spreading tree, often of several stems; round, heart-shaped leaves.
        "eastern-redbud" => TreeParams {
            shape: 2, base_size: 0.15, scale: 8., scale_v: 2., levels: 3,
            ratio: 0.018, ratio_power: 1.3, flare: 0.4, base_splits: 2,
            leaves: 63.2, leaf_scale: 0.13, leaf_scale_x: 1., attraction_up: 0.3, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 35.), 0.25, 30., 10.),
                level(55., -15., 137.5, 40., 22., 0.6, 0.12, 1., 6, 0., 0., 50.),
                level(45., 15., -180., 30., 18., 0.45, 0.1, 1., 3, 0., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Cordate)
        },

        // Conifers: a level of near-level branches in whorls, of twigs, and tufts of needles.
        // Tall, conical, its branches drooping and upturned at their tips.
        "douglas-fir" => TreeParams {
            shape: 0, base_size: 0.15, scale: 45., scale_v: 8., levels: 3,
            ratio: 0.018, ratio_power: 1.4, flare: 0.8, lobes: 0, lobe_depth: 0.,
            leaves: 45., leaf_scale: 0.22, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: -0.5, wander: 0.02, branch_loss: 0.06,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 6.),
                level(80., 15., 137.5, 30., 110., 0.28, 0.05, 1., 5, -15., 15., 25.),
                level(65., 15., -180., 25., 25., 0.35, 0.1, 1., 3, 10., 0., 20.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A colossal, flared and buttressed trunk, its crown narrow and rounded, high on a
        // long bole; branches stout, curving up; foliage of awl-shaped scales.
        "giant-sequoia" => TreeParams {
            shape: 4, base_size: 0.35, scale: 55., scale_v: 10., levels: 3,
            ratio: 0.045, ratio_power: 1.5, flare: 1.8, lobes: 7, lobe_depth: 0.12,
            leaves: 50., leaf_scale: 0.2, leaf_scale_x: 0.25, leaf_bend: 0.2, leaf_shape: LeafShape::Needles,
            attraction_up: 1.2, wander: 0.03, branch_loss: 0.15,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 4.),
                level(75., 10., 137.5, 30., 80., 0.2, 0.05, 1., 5, 30., 0., 30.),
                level(55., 15., 137.5, 30., 30., 0.5, 0.1, 1., 3, 0., 0., 30.),
                level(45., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // The tallest of trees: a narrow cone on a long clear trunk, its short branches
        // drooping; flat sprays of needles in two ranks.
        "coast-redwood" => TreeParams {
            shape: 0, base_size: 0.4, scale: 60., scale_v: 10., levels: 3,
            ratio: 0.025, ratio_power: 1.4, flare: 1.2, lobes: 5, lobe_depth: 0.1,
            leaves: 40., leaf_scale: 0.2, leaf_scale_x: 0.2, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: -0.8, wander: 0.02, branch_loss: 0.15,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 4.),
                level(85., 10., 137.5, 30., 110., 0.18, 0.05, 1., 4, -10., 0., 20.),
                level(70., 15., -180., 25., 25., 0.4, 0.1, 1., 3, 0., 0., 20.),
                level(50., 15., -180., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A conical crown of drooping branches turning up at their tips, hung with flat,
        // fern-like sprays of scale leaves.
        "western-red-cedar" => TreeParams {
            shape: 0, base_size: 0.1, scale: 40., scale_v: 8., levels: 3,
            ratio: 0.024, ratio_power: 1.4, flare: 1.4, lobes: 6, lobe_depth: 0.12,
            leaves: 45., leaf_scale: 0.18, leaf_scale_x: 0.3, leaf_bend: 0.3, leaf_shape: LeafShape::Needles,
            attraction_up: -1.2, wander: 0.02, branch_loss: 0.05,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 6.),
                level(70., 15., 137.5, 30., 100., 0.3, 0.05, 1., 6, -40., 50., 25.),
                level(60., 15., -180., 25., 30., 0.35, 0.1, 1., 3, 0., 0., 20.),
                level(50., 15., -180., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Tiers of long, level branches, irregular and wind-swept in old trees; soft, slender
        // needles in fives.
        "eastern-white-pine" => TreeParams {
            shape: 2, base_size: 0.3, scale: 30., scale_v: 6., levels: 3,
            ratio: 0.018, ratio_power: 1.4, flare: 0.6,
            leaves: 254., leaf_scale: 0.297, leaf_scale_x: 0.1, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.4, wander: 0.05, branch_loss: 0.2,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 20.),
                split(level(80., -10., 137.5, 40., 40., 0.55, 0.2, 1., 6, -10., 15., 50.), 0.1, 20., 10.),
                level(50., 15., -180., 30., 22., 0.45, 0.1, 1., 3, 0., 0., 30.),
                level(40., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Broad and dense, often several trunks fused into one, of reddish flaking bark; flat,
        // dark needles in two ranks.
        "european-yew" => TreeParams {
            shape: 1, base_size: 0.05, scale: 12., scale_v: 3., levels: 3,
            ratio: 0.05, ratio_power: 1.6, flare: 0.8, lobes: 6, lobe_depth: 0.18,
            base_splits: 3, leaves: 126., leaf_scale: 0.0785, leaf_scale_x: 0.25, leaf_bend: 0.2, leaf_shape: LeafShape::Needles,
            attraction_up: 0.2, wander: 0.08, branch_loss: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 8, 0., 0., 30.), 0.15, 20., 10.),
                level(60., -20., 137.5, 30., 50., 0.5, 0.1, 1., 6, 10., -20., 50.),
                level(50., 15., -180., 25., 30., 0.4, 0.1, 1., 3, 0., 0., 20.),
                level(50., 15., -180., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A tall trunk and, in old trees, an umbrella of long, rope-like branches curving up,
        // clad all over in hard, sharp, overlapping scale leaves.
        "monkey-puzzle" => TreeParams {
            shape: 4, base_size: 0.5, scale: 25., scale_v: 5., levels: 2,
            ratio: 0.03, ratio_power: 1.6, flare: 0.5,
            leaves: 700., leaf_scale: 0.25, leaf_scale_x: 0.45, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0., wander: 0.02, branch_loss: 0.05,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 4.),
                level(80., -20., 72., 10., 30., 0.35, 0.05, 1., 8, 60., 0., 15.),
                level(40., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // Broadly conical, its leader drooping, its branches level and pendulous at their
        // tips; tufts of soft blue-green needles.
        "deodar" => TreeParams {
            shape: 0, base_size: 0.08, scale: 35., scale_v: 6., levels: 3,
            ratio: 0.02, ratio_power: 1.4, flare: 0.8,
            leaves: 108., leaf_scale: 0.177, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: -1., wander: 0.03, branch_loss: 0.05,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 8.),
                level(85., 10., 137.5, 30., 70., 0.4, 0.08, 1., 6, -5., -25., 20.),
                level(55., 15., 137.5, 30., 25., 0.35, 0.1, 1., 3, -20., 0., 20.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A coastal pine bent by the wind: leaning, its trunk crooked, its crown irregular
        // and flat-topped; stiff, dark needles in pairs.
        "japanese-black-pine" => TreeParams {
            shape: 2, base_size: 0.35, scale: 15., scale_v: 4., levels: 3,
            ratio: 0.022, ratio_power: 1.4, flare: 0.5,
            leaves: 134., leaf_scale: 0.2, leaf_scale_x: 0.14, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.5, wander: 0.12, lean: 14., lean_v: 8., branch_loss: 0.2,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 50.),
                split(level(65., -25., 137.5, 50., 30., 0.6, 0.2, 1., 6, -25., 20., 70.), 0.15, 25., 15.),
                level(50., 15., 137.5, 30., 22., 0.4, 0.1, 1., 3, -10., 0., 40.),
                level(40., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A conifer of swamps that sheds its needles: a buttressed, fluted base, a narrow
        // cone of short branches, soft feathery sprays.
        "bald-cypress" => TreeParams {
            shape: 0, base_size: 0.2, scale: 30., scale_v: 6., levels: 3,
            ratio: 0.022, ratio_power: 1.4, flare: 2.5, lobes: 8, lobe_depth: 0.25,
            leaves: 45., leaf_scale: 0.14, leaf_scale_x: 0.25, leaf_bend: 0.3, leaf_shape: LeafShape::Needles,
            attraction_up: 0.2, wander: 0.03, branch_loss: 0.1, autumn_v: 0.3,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 6.),
                level(70., 15., 137.5, 30., 70., 0.3, 0.08, 1., 5, 0., 0., 25.),
                level(60., 15., -180., 25., 30., 0.35, 0.1, 1., 3, 0., 0., 20.),
                level(50., 15., -180., 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A big, broad-based cone of level branches with hanging side shoots; stiff, sharp,
        // blue-green needles.
        "sitka-spruce" => TreeParams {
            shape: 0, base_size: 0.1, scale: 45., scale_v: 8., levels: 3,
            ratio: 0.02, ratio_power: 1.4, flare: 1., lobes: 4, lobe_depth: 0.08,
            leaves: 45., leaf_scale: 0.2, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: -0.4, wander: 0.02, branch_loss: 0.06,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 6.),
                level(80., 15., 137.5, 30., 110., 0.3, 0.05, 1., 5, -5., 10., 25.),
                level(80., 15., -180., 25., 25., 0.35, 0.1, 1., 3, 25., 0., 20.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },

        // Palms and their like: an unbranched trunk crowned by fronds, their leaflets in two
        // ranks (`tree::species`' palm).
        // A slender trunk leaning and curving towards the light or the sea; long, arching
        // fronds, their leaflets drooping.
        "coconut-palm" => TreeParams {
            shape: 4, base_size: 0.96, scale: 20., scale_v: 4., levels: 2,
            ratio: 0.014, ratio_power: 2., flare: 0.6,
            leaves: 365., leaf_scale: 0.7, leaf_scale_x: 0.08, leaf_bend: 0., attraction_up: 0.,
            lean: 12., lean_v: 8., wander: 0.02,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.6, 12, 18., 0., 10.),
                level(55., -45., 137.5, 5., 28., 0.28, 0.05, 1., 10, 90., 0., 20.),
                level(80., 10., -180., 10., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A straight, stout trunk rough with the bases of old fronds; stiff, grey-green
        // fronds rising and arching.
        "date-palm" => TreeParams {
            shape: 4, base_size: 0.92, scale: 18., scale_v: 4., levels: 2,
            ratio: 0.03, ratio_power: 2., flare: 0.4, roughness: 0.3,
            leaves: 80., leaf_scale: 0.5, leaf_scale_x: 0.1, leaf_bend: 0., attraction_up: 0.,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.4, 12, 0., 0., 8.),
                level(45., -40., 137.5, 5., 40., 0.3, 0.05, 1., 10, 55., 0., 15.),
                level(60., 10., -180., 10., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A pseudostem of leaf sheaths, 3 m to the crown and 30 cm across at its swollen base,
        // crowned by a dozen leaves of 2 m on stalks half a metre long, the older ones arching
        // over and torn by the wind; three dead hanging (`musa`).
        "banana" => TreeParams {
            form: PlantForm::Musa, scale: 2.8, scale_v: 0.4, ratio: 0.062, lobes: 8,
            leaf_scale: 2.4, leaf_scale_x: 0.27, dead_branches: 0.4, lean: 3., lean_v: 3.,
            stems: vec![level(0., 0., 0., 0., 0., 1., 0., 0., 1, 0., 0., 0.), level(0., 0., 0., 0., 11., 0., 0., 0., 1, 0., 0., 0.)],
            ..d
        },
        // A grove: many straight, unbranched culms from one rhizome, with short side
        // branches at their nodes bearing sprays of narrow leaves.
        "moso-bamboo" => TreeParams {
            shape: 4, base_size: 0.4, scale: 14., scale_v: 3., levels: 3,
            ratio: 0.008, ratio_power: 1.2, flare: 0., base_splits: 12,
            leaves: 187., leaf_scale: 0.12, leaf_scale_x: 0.14, leaf_bend: 0.2, attraction_up: -0.5, wander: 0.01,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 0.2, 10, 4., 0., 6.), 0., 6., 3.),
                level(55., 10., 137.5, 30., 30., 0.15, 0.05, 1., 3, 20., 0., 20.),
                level(50., 15., -180., 30., 6., 0.6, 0.1, 1., 2, 10., 0., 20.),
                level(30., 10., -180., 20., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // An upturned umbrella: a stout trunk forking again and again into a dense, flat-
        // topped crown, the stiff strap leaves only in tufts at the ends.
        "dragon-blood-tree" => TreeParams {
            shape: 3, base_size: 0.45, scale: 8., scale_v: 1.5, levels: 3,
            ratio: 0.06, ratio_power: 1.3, flare: 0.8, roughness: 0.05,
            leaves: 625., leaf_scale: 0.5, leaf_scale_x: 0.07, leaf_bend: 0.1, attraction_up: 1.5, wander: 0.02,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 4, 0., 0., 4.),
                split(level(45., 10., 137.5, 30., 4., 0.45, 0.05, 1., 3, 10., 0., 10.), 1., 30., 6.),
                split(level(35., 10., 90., 30., 2., 0.5, 0.05, 1., 2, 0., 0., 10.), 1., 25., 6.),
                level(60., 25., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A short, blackened trunk, crowned with a great skirt of thin, wiry leaves.
        "grass-tree" => TreeParams {
            shape: 4, base_size: 0.85, scale: 2.5, scale_v: 0.8, levels: 1,
            ratio: 0.1, ratio_power: 1., flare: 0.2, roughness: 0.35,
            leaves: 140., leaf_scale: 0.9, leaf_scale_x: 0.012, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0., lean_v: 6.,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.95, 6, 0., 0., 8.),
                level(30., -40., 137.5, 20., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A smooth, pale trunk forking evenly into a rounded crown, each branch ending in a
        // rosette of thick, succulent leaves.
        "quiver-tree" => TreeParams {
            shape: 1, base_size: 0.35, scale: 5., scale_v: 1.5, levels: 3,
            ratio: 0.08, ratio_power: 1.2, flare: 1., roughness: 0.04,
            leaves: 216., leaf_scale: 0.25, leaf_scale_x: 0.18, leaf_bend: 0.3, attraction_up: 1., wander: 0.02,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 4, 0., 0., 4.),
                split(level(35., 10., 137.5, 30., 2., 0.6, 0.05, 1., 3, 0., 0., 8.), 1., 28., 6.),
                split(level(35., 10., 90., 30., 2., 0.6, 0.05, 1., 2, 0., 0., 8.), 1., 25., 6.),
                level(45., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A broad, spreading dome much wider than tall, its long horizontal limbs; large,
        // leathery leaves.
        "banyan" => TreeParams {
            shape: 2, base_size: 0.15, scale: 20., scale_v: 4., levels: 3,
            ratio: 0.04, ratio_power: 1.5, lobes: 9, lobe_depth: 0.25, flare: 1.4,
            base_splits: 3, leaves: 219., leaf_scale: 0.354, leaf_scale_x: 0.55, attraction_up: 1.2, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 40.), 0.3, 40., 10.),
                split(level(75., 10., 137.5, 40., 18., 1.1, 0.15, 1., 10, 20., -10., 40.), 0.2, 25., 10.),
                level(55., 15., 137.5, 30., 30., 0.35, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // A dense, dark dome of an evergreen; long, narrow, glossy leaves in clusters,
        // drooping.
        "mango" => TreeParams {
            shape: 1, base_size: 0.15, scale: 18., scale_v: 4., levels: 3,
            ratio: 0.022, ratio_power: 1.35, flare: 0.8,
            leaves: 107., leaf_scale: 0.32, leaf_scale_x: 0.22, leaf_bend: 0.1, attraction_up: 0.8, wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.2, 30., 10.),
                split(level(50., -15., 137.5, 40., 30., 0.6, 0.12, 1., 8, 0., 0., 50.), 0.15, 20., 10.),
                level(45., 15., 137.5, 30., 35., 0.35, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            leaf_curl: -0.3,
            ..broad(LeafShape::Lanceolate)
        },
        // An open, irregular, spreading crown of fern-like compound leaves.
        "jacaranda" => TreeParams {
            shape: 2, base_size: 0.25, scale: 12., scale_v: 3., levels: 3,
            ratio: 0.02, ratio_power: 1.35, flare: 0.6, base_splits: 2,
            leaves: 31., leaf_scale: 0.4, leaf_scale_x: 0.35, leaf_lobes: 10, leaf_bend: 0.6, attraction_up: 1., wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 40.), 0.3, 30., 10.),
                split(level(45., -15., 137.5, 40., 18., 0.7, 0.15, 1., 8, 15., 0., 50.), 0.2, 25., 10.),
                level(50., 15., 137.5, 30., 16., 0.4, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // A wide, flat umbrella, far broader than tall; feathery compound leaves.
        "flame-tree" => TreeParams {
            shape: 2, base_size: 0.25, scale: 10., scale_v: 2., levels: 3,
            ratio: 0.03, ratio_power: 1.4, flare: 1.2, lobes: 5, lobe_depth: 0.15, base_splits: 2,
            leaves: 40., leaf_scale: 0.45, leaf_scale_x: 0.35, leaf_lobes: 10, leaf_bend: 0.7, attraction_up: 2., wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 30.), 0.35, 40., 10.),
                split(level(70., 10., 137.5, 40., 14., 1., 0.15, 1., 10, 40., 0., 40.), 0.25, 25., 10.),
                level(60., 15., 137.5, 30., 20., 0.35, 0.1, 1., 3, -20., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // Tall and straight, its crown open; enormous rough leaves, in opposite pairs.
        "teak" => TreeParams {
            shape: 7, base_size: 0.4, scale: 30., scale_v: 5., levels: 3,
            ratio: 0.018, ratio_power: 1.3, lobes: 6, lobe_depth: 0.12, flare: 0.9,
            leaves: 17., leaf_scale: 0.55, leaf_scale_x: 0.6, leaf_bend: 0.3, attraction_up: 0.6,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 10, 0., 0., 15.),
                level(50., -15., -180., 30., 30., 0.35, 0.08, 1., 6, 0., 0., 40.),
                level(45., 10., -180., 30., 12., 0.45, 0.1, 1., 3, 0., 0., 40.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Obovate)
        },
        // A massive, wide-spreading tree of several trunks, leaning over cliffs and shores;
        // leathery leaves, white-felted beneath.
        "pohutukawa" => TreeParams {
            shape: 2, base_size: 0.1, scale: 15., scale_v: 3., levels: 3,
            ratio: 0.03, ratio_power: 1.4, lobes: 6, lobe_depth: 0.15, flare: 1., base_splits: 4,
            leaves: 107., leaf_scale: 0.2, leaf_scale_x: 0.5, attraction_up: 0.6, wander: 0.1, lean_v: 10.,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 8, 0., 0., 50.), 0.3, 35., 15.),
                split(level(65., 10., 137.5, 40., 24., 0.7, 0.15, 1., 8, 20., -15., 60.), 0.2, 25., 10.),
                level(55., 15., 137.5, 30., 35., 0.35, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // A spreading, open dome of a tree; huge, deeply cut leaves held at the branches'
        // ends.
        "breadfruit" => TreeParams {
            shape: 1, base_size: 0.25, scale: 16., scale_v: 3., levels: 3,
            ratio: 0.022, ratio_power: 1.35, flare: 0.7,
            leaves: 24., leaf_scale: 0.6, leaf_scale_x: 0.75, leaf_lobes: 7, leaf_bend: 0.4, attraction_up: 0.7,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 20.),
                split(level(55., -15., 137.5, 40., 16., 0.55, 0.1, 1., 6, 10., 0., 40.), 0.1, 20., 10.),
                level(45., 15., 137.5, 30., 10., 0.3, 0.1, 1., 3, 0., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lobed)
        },
        // A short, branching trunk on a cone of stilt roots; long, sword-like leaves in
        // spiralling tufts at the branches' ends.
        "pandanus" => TreeParams {
            shape: 2, base_size: 0.35, scale: 7., scale_v: 2., levels: 3,
            ratio: 0.03, ratio_power: 1.5, flare: 1.6, lobes: 5, lobe_depth: 0.3,
            leaves: 71.4, leaf_scale: 0.9, leaf_scale_x: 0.07, leaf_bend: 0., attraction_up: 0.5, wander: 0.08,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0.1, 0.8, 8, 10., 0., 30.),
                split(level(50., -10., 137.5, 30., 6., 0.5, 0.15, 0.9, 6, 30., 0., 40.), 0.4, 30., 10.),
                level(40., 10., 137.5, 20., 3., 0.3, 0.1, 0.9, 3, 0., 0., 20.),
                level(60., 30., 137.5, 20., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            leaf_curl: -0.15,
            ..broad(LeafShape::Lanceolate)
        },
        // Gnarled and irregular, a small tree on lava and a tall one in the rainforest; small,
        // round, leathery leaves, grey with hairs on dry ground.
        "ohia-lehua" => TreeParams {
            shape: 4, base_size: 0.2, scale: 12., scale_v: 4., levels: 3,
            ratio: 0.02, ratio_power: 1.35, flare: 0.8, lobes: 4, lobe_depth: 0.1,
            leaves: 161., leaf_scale: 0.066, leaf_scale_x: 0.85, attraction_up: 0.5, wander: 0.12,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 8, 0., 0., 60.), 0.2, 30., 15.),
                split(level(50., -15., 137.5, 40., 24., 0.55, 0.15, 1., 8, 15., 0., 70.), 0.15, 25., 10.),
                level(45., 15., 137.5, 30., 30., 0.35, 0.1, 1., 4, 0., 0., 50.),
                level(45., 10., -180., 20., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Orbicular)
        },
        // A large, spreading tree of massive limbs; its "leaves" are phyllodes, flattened
        // leafstalks, curved like a sickle with veins along them.
        "koa" => TreeParams {
            shape: 2, base_size: 0.3, scale: 22., scale_v: 5., levels: 3,
            ratio: 0.025, ratio_power: 1.4, flare: 0.9, lobes: 5, lobe_depth: 0.12, base_splits: 2,
            leaves: 165., leaf_scale: 0.225, leaf_scale_x: 0.18, leaf_bend: 0.2, attraction_up: 0.8, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 30.), 0.25, 35., 10.),
                split(level(60., 10., 137.5, 40., 22., 0.55, 0.15, 1., 8, 20., -10., 50.), 0.2, 25., 10.),
                level(50., 15., 137.5, 30., 30., 0.35, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            leaf_curl: 0.35,
            ..broad(LeafShape::Lanceolate)
        },
        // A sprawling, tangled tree, its limbs bending to the ground and rooting; broad,
        // heart-shaped leaves, pale beneath.
        "sea-hibiscus" => TreeParams {
            shape: 2, base_size: 0.05, scale: 8., scale_v: 2., levels: 3,
            ratio: 0.025, ratio_power: 1.4, flare: 0.6, base_splits: 4,
            leaves: 44.9, leaf_scale: 0.2, leaf_scale_x: 1., attraction_up: -0.3, wander: 0.15, lean_v: 20.,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 8, 30., 0., 60.), 0.3, 35., 15.),
                split(level(70., 10., 137.5, 40., 14., 0.8, 0.15, 1., 8, 40., -20., 60.), 0.2, 25., 10.),
                level(55., 15., 137.5, 30., 18., 0.35, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Cordate)
        },
        // A colossal, smooth, columnar trunk without taper or branches for half its height,
        // then a crown of a few massive limbs; thick, leathery, parallel-veined leaves.
        "kauri" => TreeParams {
            shape: 3, base_size: 0.55, scale: 40., scale_v: 8., levels: 3,
            ratio: 0.05, ratio_power: 1.6, flare: 0.6, roughness: 0.05,
            leaves: 401., leaf_scale: 0.27, leaf_scale_x: 0.3, attraction_up: 1.2, wander: 0.04,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 0.4, 10, 0., 0., 4.),
                split(level(50., 15., 137.5, 50., 8., 0.6, 0.15, 1., 8, 20., -10., 40.), 0.35, 30., 10.),
                level(50., 15., 137.5, 30., 30., 0.35, 0.1, 1., 4, 0., 0., 40.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A massive, crooked, spreading eucalypt of the rivers, its bark peeling to white and
        // grey; narrow, hanging leaves.
        "river-red-gum" => TreeParams {
            shape: 2, base_size: 0.15, scale: 25., scale_v: 6., levels: 3,
            ratio: 0.03, ratio_power: 1.4, lobes: 5, lobe_depth: 0.12, flare: 1.,
            base_splits: 2, leaves: 205., leaf_scale: 0.33, leaf_scale_x: 0.12, leaf_bend: 0., attraction_up: -0.6,
            wander: 0.12, lean_v: 8., branch_loss: 0.15,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 60.), 0.35, 35., 15.),
                split(level(55., 15., 137.5, 40., 18., 0.6, 0.2, 1., 8, 20., -20., 80.), 0.25, 25., 10.),
                level(45., 15., 137.5, 30., 30., 0.4, 0.15, 1., 4, 0., 0., 50.),
                tip.clone(),
            ],
            ..broad(LeafShape::Lanceolate)
        },

        // Shrubs.
        // A dense, rounded thicket of many stems; long, leathery, glossy leaves crowded at the
        // ends of the shoots.
        "rhododendron" => TreeParams {
            shape: 1, base_size: 0., scale: 4., scale_v: 1., levels: 3,
            ratio: 0.02, ratio_power: 1.3, flare: 0.1, base_splits: 6,
            leaves: 100., leaf_scale: 0.16, leaf_scale_x: 0.32, leaf_bend: 0.3, attraction_up: 0.6, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.2, 1., 6, 0., 0., 40.), 0.2, 25., 10.),
                level(40., 15., 137.5, 40., 18., 0.5, 0.15, 1., 4, 0., 0., 40.),
                level(35., 10., 137.5, 30., 6., 0.3, 0.1, 1., 2, 0., 0., 20.),
                level(60., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // A dense, narrow cone of an evergreen; stiff, glossy, wavy leaves.
        "holly" => TreeParams {
            shape: 0, base_size: 0.05, scale: 8., scale_v: 2., levels: 3,
            ratio: 0.016, ratio_power: 1.3, flare: 0.4,
            leaves: 30., leaf_scale: 0.09, leaf_scale_x: 0.55, attraction_up: 0.4, wander: 0.05,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 8, 0., 0., 15.),
                level(60., -15., 137.5, 30., 50., 0.35, 0.08, 1., 5, 0., 0., 40.),
                level(45., 10., 137.5, 30., 20., 0.4, 0.1, 1., 3, 0., 0., 30.),
                tip.clone(),
            ],
            leaf_fold: 0.2,
            ..broad(LeafShape::Elliptic)
        },
        // A dense mound of fine twigs and tiny, glossy leaves.
        "box" => TreeParams {
            shape: 1, base_size: 0., scale: 2.5, scale_v: 0.8, levels: 3,
            ratio: 0.015, ratio_power: 1.3, flare: 0., base_splits: 5,
            leaves: 76.3, leaf_scale: 0.03, leaf_scale_x: 0.6, attraction_up: 0.5, wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.2, 1., 5, 0., 0., 30.), 0.15, 25., 10.),
                level(45., 15., 137.5, 30., 30., 0.45, 0.1, 1., 3, 0., 0., 30.),
                level(45., 10., -180., 30., 20., 0.35, 0.1, 1., 2, 0., 0., 20.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // A suckering thicket of upright stems; heart-shaped leaves in pairs.
        "common-lilac" => TreeParams {
            shape: 3, base_size: 0.15, scale: 5., scale_v: 1., levels: 3,
            ratio: 0.014, ratio_power: 1.3, flare: 0.1, base_splits: 6,
            leaves: 23., leaf_scale: 0.11, leaf_scale_x: 0.8, attraction_up: 0.6, wander: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 6, 0., 0., 20.), 0.05, 15., 6.),
                level(40., 15., -180., 30., 25., 0.4, 0.1, 1., 4, 0., 0., 30.),
                level(40., 10., -180., 30., 12., 0.4, 0.1, 1., 2, 0., 0., 20.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Cordate)
        },
        // Arching, corky stems from the base; compound leaves of five leaflets, opposite.
        "elder" => TreeParams {
            shape: 1, base_size: 0.1, scale: 5., scale_v: 1., levels: 3,
            ratio: 0.016, ratio_power: 1.3, flare: 0.2, base_splits: 5,
            leaves: 31.4, leaf_scale: 0.24, leaf_scale_x: 0.38, leaf_lobes: 2, leaf_bend: 0.4, attraction_up: -0.3, wander: 0.06,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 6, 25., 0., 30.), 0.1, 20., 10.),
                level(45., 15., -180., 30., 20., 0.45, 0.1, 1., 4, 20., 0., 30.),
                level(45., 10., -180., 30., 8., 0.35, 0.1, 1., 2, 0., 0., 20.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // A dense, spiny dome; its leaves reduced to green spines.
        "gorse" => TreeParams {
            shape: 1, base_size: 0., scale: 1.8, scale_v: 0.5, levels: 3,
            ratio: 0.015, ratio_power: 1.3, flare: 0., base_splits: 6,
            leaves: 40., leaf_scale: 0.035, leaf_scale_x: 0.15, leaf_bend: 0., leaf_shape: LeafShape::Needles,
            attraction_up: 0.6, wander: 0.08,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.2, 1., 5, 0., 0., 30.), 0.15, 25., 10.),
                level(40., 15., 137.5, 30., 30., 0.5, 0.15, 1., 3, 0., 0., 30.),
                level(45., 10., 137.5, 30., 14., 0.4, 0.1, 1., 2, 0., 0., 20.),
                level(50., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..d
        },
        // A many-stemmed bush of upright shoots; narrow, leathery leaves in whorls of three.
        "oleander" => TreeParams {
            shape: 1, base_size: 0.1, scale: 4., scale_v: 1., levels: 3,
            ratio: 0.014, ratio_power: 1.3, flare: 0., base_splits: 7,
            leaves: 88.2, leaf_scale: 0.16, leaf_scale_x: 0.16, leaf_bend: 0.2, attraction_up: 0.4, wander: 0.04,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.15, 1., 6, 10., 0., 20.), 0.05, 15., 6.),
                level(35., 10., 120., 20., 14., 0.4, 0.1, 1., 3, 0., 0., 20.),
                level(35., 10., 120., 20., 6., 0.4, 0.1, 1., 2, 0., 0., 20.),
                level(50., 10., 120., 15., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Lanceolate)
        },
        // A dense, conical evergreen of many stems; dark, aromatic, wavy-edged leaves.
        "bay-laurel" => TreeParams {
            shape: 0, base_size: 0.05, scale: 8., scale_v: 2., levels: 3,
            ratio: 0.015, ratio_power: 1.3, flare: 0.3, base_splits: 3,
            leaves: 46., leaf_scale: 0.1, leaf_scale_x: 0.36, attraction_up: 0.8, wander: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.1, 1., 8, 0., 0., 15.), 0.05, 15., 6.),
                level(40., -15., 137.5, 30., 40., 0.35, 0.08, 1., 5, 0., 0., 30.),
                level(40., 10., 137.5, 30., 16., 0.4, 0.1, 1., 3, 0., 0., 30.),
                tip.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // Crooked, polished red-brown stems; small, stiff, grey-green leaves held edge-on to
        // the sun.
        "manzanita" => TreeParams {
            shape: 2, base_size: 0.15, scale: 3., scale_v: 1., levels: 3,
            ratio: 0.03, ratio_power: 1.4, flare: 0.2, base_splits: 4, roughness: 0.05,
            leaves: 104., leaf_scale: 0.05, leaf_scale_x: 0.7, leaf_bend: -0.2, attraction_up: 0.5, wander: 0.18,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.2, 1., 6, 0., 0., 70.), 0.3, 35., 15.),
                split(level(45., 15., 137.5, 40., 14., 0.55, 0.2, 1., 5, 0., 0., 70.), 0.2, 25., 10.),
                level(45., 15., 137.5, 30., 16., 0.35, 0.1, 1., 3, 0., 0., 40.),
                level(30., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Ovate)
        },
        // A thicket of stout, sparsely branched stems topped by long, arching compound leaves.
        "smooth-sumac" => TreeParams {
            shape: 2, base_size: 0.4, scale: 3.5, scale_v: 1., levels: 2,
            ratio: 0.02, ratio_power: 1.3, flare: 0., base_splits: 5,
            leaves: 61.4, leaf_scale: 0.4, leaf_scale_x: 0.25, leaf_lobes: 7, leaf_bend: 0.5, attraction_up: 0.6, wander: 0.05,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.2, 1., 6, 0., 0., 25.), 0.1, 25., 10.),
                level(50., 15., 137.5, 30., 6., 0.4, 0.1, 1., 3, 0., 0., 30.),
                level(55., 15., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Pinnate)
        },
        // A small, upright shrub of tiers of level branches; glossy, wavy leaves in opposite
        // pairs.
        "coffee" => TreeParams {
            shape: 4, base_size: 0.15, scale: 3.5, scale_v: 0.8, levels: 2,
            ratio: 0.015, ratio_power: 1.3, flare: 0.1,
            leaves: 36.5, leaf_scale: 0.15, leaf_scale_x: 0.4, leaf_bend: 0.3, attraction_up: -0.3, wander: 0.03,
            stems: vec![
                level(0., 0., 0., 0., 0., 1., 0., 1., 6, 0., 0., 8.),
                level(70., 10., -180., 15., 40., 0.4, 0.1, 1., 4, -15., 0., 15.),
                opposite.clone(),
            ],
            ..broad(LeafShape::Elliptic)
        },
        // A few thick stems from a woody base, each with large, leathery, upturned leaves.
        "king-protea" => TreeParams {
            shape: 1, base_size: 0.25, scale: 1.4, scale_v: 0.4, levels: 2,
            ratio: 0.03, ratio_power: 1.2, flare: 0., base_splits: 5,
            leaves: 41.4, leaf_scale: 0.14, leaf_scale_x: 0.55, leaf_bend: 0.1, attraction_up: 0.8, wander: 0.04,
            stems: vec![
                split(level(0., 0., 0., 0., 0., 1., 0.2, 1., 4, 20., 0., 20.), 0.1, 25., 10.),
                level(35., 10., 137.5, 30., 6., 0.35, 0.1, 1., 2, 0., 0., 20.),
                level(30., 10., 137.5, 30., 0., 0., 0., 1., 1, 0., 0., 0.),
            ],
            ..broad(LeafShape::Obovate)
        },
        _ => return None,
    };
    Some(p)
}

/// The catalogue's species, in its order: `tree::SPECIES`.
pub fn species() -> impl Iterator<Item = &'static str> {
    CATALOGUE.iter().map(|e| e.species)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalogue and the species are the same, and every species grown here grows, with
    /// leaves, and with a leaf material that parses.
    #[test]
    fn test_the_catalogue_is_the_species() {
        let names: Vec<&str> = species().collect();
        assert_eq!(names.as_slice(), crate::procedural::tree::SPECIES, "the catalogue and tree::SPECIES differ");
        let mut seen = std::collections::HashSet::new();
        for e in CATALOGUE {
            assert!(seen.insert(e.species), "{} twice", e.species);
            assert!(!e.realms.is_empty() && !e.region.is_empty(), "{}", e.species);
            assert!(crate::procedural::tree::species(e.species).is_some(), "{} isn't grown", e.species);
            let m = leaf_material(e.species).unwrap();
            crate::scenefile::SceneFile::parse_leaf(&m);
        }
    }

    /// Each species' leaf area index: its leaves' area over its crown's footprint (a circle
    /// through its leaves 90% of the way out from the trunk), with its leaves and height, for
    /// judging the catalogue's species against the first ones'. (`cargo test --release
    /// measure_leaf_area -- --ignored --nocapture`.)
    #[test]
    #[ignore]
    fn measure_leaf_area() {
        use crate::procedural::tree::{generate, params};
        println!("{:24} {:>7} {:>9} {:>6} {:>6} {:>6}", "species", "leaves", "triangles", "height", "radius", "LAI");
        for name in crate::procedural::tree::SPECIES {
            let p = params(name, &Value::Null);
            if p.form != crate::procedural::tree::PlantForm::Branching { continue }
            let mut lai = vec![];
            let mut row = (0, 0, 0., 0.);
            for seed in 1..=3 {
                let m = generate(&p, seed, crate::na::Vector3::zeros());
                let area: f64 = m.leaves.iter().map(|t| { let t = &t.item; (t.v1 - t.v0).cross(&(t.v2 - t.v0)).norm() / 2. }).sum();
                let mut out: Vec<f64> = m.leaves.iter().map(|t| t.item.v0.xz().norm()).collect();
                out.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let r = out.get(out.len() * 9 / 10).copied().unwrap_or(0.).max(0.5);
                let height = m.leaves.iter().map(|t| t.item.v0.y).fold(0., f64::max);
                lai.push(area / (std::f64::consts::PI * r * r));
                row = (m.leaves.len() / m.leaf_triangles.max(1), m.leaves.len(), height, r);
            }
            println!("{:24} {:>7} {:>9} {:>6.1} {:>6.1} {:>6.2}", name, row.0, row.1, row.2, row.3, lai.iter().sum::<f64>() / 3.);
        }
    }

    /// Every realm has plants of its own.
    #[test]
    fn test_every_realm_has_plants() {
        for r in Realm::ALL {
            let n = CATALOGUE.iter().filter(|e| e.realms.contains(&r)).count();
            assert!(n >= 4, "{} has {} plants", r.name(), n);
        }
    }

    /// The catalogue's leaves can't reflect and transmit more than all the light.
    #[test]
    fn test_leaves_are_physical() {
        for e in CATALOGUE {
            let g = &e.leaf.green;
            for k in 0..3 {
                assert!(g.reflectance[k] + g.transmittance[k] < 1., "{}", e.species);
            }
        }
    }
}
