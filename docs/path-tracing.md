# Path tracing: where each rule comes from

ORION's path tracer reads the title's data and works out the light itself. This page lists every rule that touches the title or decides how light looks, and where it comes from. It is experimental and off by default. Inside the game it shows most on wet ground at night and on pools; in an ordinary street by day the picture is nearly the same as without it, at about twice the cost of a frame on an RX 7600.

- **Format** means reading or writing data the title owns: how a normal is packed, where a lamp's reach is stored, which register a table is in. ORION has to match it.
- **Look** means a choice about how light behaves. It has to be published work, named here, or ORION's own.

The shaders are in `crates/larp-gpu/src/pathtracing/shaders`. Line numbers are those of the change that added this page; the function names outlast them. Two tests in `tests.rs` guard the table: `no_material_program_of_the_title_is_repeated` fails if the replaced numbers return, and `the_lobes_sum_to_what_their_fits_say` holds ORION's two fits to the integrals they stand for.

## Look

| Rule | Where | Source | Replaced or kept, and why |
| --- | --- | --- | --- |
| Mirror lobe | `path.hlsl` 86 to 110, `eachWay`, `facets` | GGX, Walter et al. 2007. Widths along and across a thread, Kulla and Conty 2017 | Kept: published |
| Shadowing of facets | `path.hlsl` 94, `shadowing` | Smith's term for both sides together, Heitz 2014 | Replaced: only one side was counted, which did not match the rest |
| Choice of facets | `path.hlsl` 139, `facet` | Heitz 2018 | Kept: published |
| What a mirror sends on of white light | `path.hlsl` 115, `whole` | ORION's fit to the integral of the two rows above, within 0.05 | Replaced: the old polynomial had no known source |
| Rough surfaces under lamps | `path.hlsl` 125 and 132, `spreads`, `spread` | Burley 2012, renormalised by Lagarde and de Rousiers 2014. The sum is ORION's fit, within 0.03 | Replaced: it was a fit to the title |
| Light in narrow places | `path.hlsl` 224, `opened` | ORION: the length of the stored cone is its half angle, and the light through it is the squared sine | Replaced: rule and constants were the title's. The cone itself is still read |
| Mirrors in narrow places | `path.hlsl` 241, `veil` | Lagarde and de Rousiers 2014 | Replaced: it was the title's |
| Light through thin sheets | `path.hlsl` 628, `throughOf` | Christensen and Burley 2015. The thickness scale, 6, is ORION's | Replaced: it was the title's |
| Light left on the front of thin sheets | `path.hlsl` 633, `frontOf` | What does not come out behind | Replaced: it was the title's, and front and back could add up to more than the light there was |
| How thin a surface is | `matter.hlsl` 37 | ORION: the stored value, and no more than what is not metal | Replaced: the title multiplies the two channels |
| Varnished cloth, along and across | `matter.hlsl` 60 | ORION's guess, 0.6 | Replaced: no source for 0.8 |
| Varnish in mirrors | `path.hlsl` 276, `varnish` | Schlick's share for rough things, Lagarde 2011. Visibility, Kelemen and Szirmay-Kalos 2001. Roughness 0.12 is ORION's | Formula kept, roughness replaced |
| Tint of velvet, leaves and plants | `matter.hlsl` 43, `path.hlsl` 214 | ORION and VIPT | Kept: chosen by eye |
| Reach of a lamp | `trace.hlsl` 441, `window` | Karis 2013 | Kept: published |
| Slopes in the lamp lists | `trace.hlsl` 439, `eased` | ORION: smoothstep between the two stored ends | Replaced: some were straight and some squared, as in the title |
| Bounds of a lamp | `trace.hlsl` 447, `clipped` | ORION: only the plane it is least inside of counts | Replaced: the title multiplies the squares of all |
| Cone of a spot | `trace.hlsl` 523, `lampLight` | Squared edge, Lagarde and de Rousiers 2014 | Replaced: it was the title's polynomial |
| Spots and flat lamps up close | `trace.hlsl` 523, `lampLight` | A disc seen from the front, Lagarde and de Rousiers 2014 | Replaced: the title's distance rule and its cap |
| Doors of a flat lamp | `trace.hlsl` 462, `doors` | The same squared edge, ORION's choice | Replaced: it was the title's curve |
| Picture in a lamp's beam | `trace.hlsl` 494, `beam` | ORION: brightness times a mix of white and the stored colour | Mix replaced. The picture is data |
| Size of a lamp in its highlight | `path.hlsl` 454, `shine` | Nearest place and widened lobe, Karis 2013. Smith's term, Heitz 2014 | Replaced: it was the title's |
| Lamps told to shine softer | `path.hlsl` 448, `softened` | ORION: squared widths add | Replaced: it was the title's |
| Picture inside a lamp's highlight | `path.hlsl` 469, `inside` | ORION: laid on the sphere or disc the lamp is, over its own mean, highlights only | Replaced: it was the title's, and also tinted dull surfaces |
| Lamps under water | `trace.hlsl` 523, `lampLight` | Beer's law with clear water as measured by Pope and Fry 1997 | Replaced: exponent and numbers were the title's |
| Shadow of clouds | `trace.hlsl` 575, `cloudAt` | Beer shadow map, Hillaire 2020. The fade at the map's edge is ORION's | Replaced: the title adds a constant and has its own fade |
| Holes in leaves and fences | `trace.hlsl` 211, `edgeOfHoles` | The edge each record states. A quarter without one, ORION's choice | Replaced: fixed thresholds of the title |
| Shade under trees | `trace.hlsl` 1149 and 1192, `smooth`, `sunCompose` | VIPT, from the rays and the title's finished shadow mask | Kept: chooses between two results and repeats no formula |
| Grain of the sun's shadow | `trace.hlsl` 1169, `shone` | ORION | Kept |
| Sky below the horizon | `trace.hlsl` 746, `skyLight` | ORION: ground that sends on 0.3, its plain grey elsewhere | Replaced: no source for 0.35 |
| Mirror share of water | `glass.hlsl` 167, `fresnel` | Schlick 1994, index 1.333 | Kept: published |
| Sun on water | `glass.hlsl` 171, `watery` | GGX, Walter et al. 2007 | Kept: published |
| Ray under water | `glass.hlsl` 195, `under` | Snell's law, a quarter of the bend. The quarter is ORION's | Replaced: it was the title's bend |
| Colour of water | `glass.hlsl` 208 | Beer's law, Pope and Fry 1997. Murk 0.40 is VIPT's | Numbers for clear water replaced |
| Waves turned away | `glass.hlsl` 306 | ORION: along the water, never mirrored upwards | Replaced: it was the title's |
| Crests, dark sides and ripples of sun | `glass.hlsl` 209 to 285, `crest`, `drowned` | VIPT | Kept: added on top of the title's water, tuned by eye |
| Sun thrown up by water | `instead.hlsl` 223, `putWaves` | Henyey and Greenstein 1941 | Kept: published. Its width is a value the title hands over |
| Light in haze | `instead.hlsl` 451, `fogLight` | Front to back sum, Wronski 2014. Scattered share 0.925, the continental average type of OPAC, Hess, Koepke and Schult 1998 | Sum kept, share replaced: no source for 0.9 |

## Format

| Data | Where | Kept because |
| --- | --- | --- |
| Normals, depth, shared exponent colours | `gather.hlsl` 26 and 42, `path.hlsl` 63 to 78, `instead.hlsl` 22 | The title writes and reads them this way |
| Kind of surface, thread angle and how uneven it is | `matter.hlsl` 32 to 66 | Unpacking only |
| Material records, vertices, texture coordinates | `trace.hlsl` 155 to 210, 305 and 311 | Layout of its buffers |
| Sun, its colour and the air's table | `lamps.hlsl` 66 to 84 | Values handed over at run time, and where the table keeps them |
| Lamp lists: place, reach, cone, size, planes, pictures | `lamps.hlsl` 95 to 165 | Values handed over at run time |
| Sky, cloud map, tree silhouettes | `lamps.hlsl` 174 and 213, `trace.hlsl` 856 | Pictures the title draws |
| Slices of its haze, the wave picture's bits | `instead.hlsl` 476 and 240 | Where its own shading looks things up |
| Glass and water surfaces | `pane.hlsl` | Copies inputs and matches frames. It holds no look rule |

What the final shading multiplies stays the title's: ORION hands it light, and the mirrored part is divided by `whole` because the title applies the mirror's share again.

## Sources

Pope and Fry 1997, Hess, Koepke and Schult 1998 and Hillaire 2020 were checked against the publications for what is taken from them here. The other papers were cited from memory and have not been checked yet.

- Burley 2012, *Physically Based Shading at Disney*.
- Christensen and Burley 2015, *Approximate Reflectance Profiles for Efficient Subsurface Scattering*.
- Heitz 2014, *Understanding the Masking-Shadowing Function in Microfacet-Based BRDFs*.
- Heitz 2018, *Sampling the GGX Distribution of Visible Normals*.
- Henyey and Greenstein 1941, *Diffuse Radiation in the Galaxy*.
- Hess, Koepke and Schult 1998, *Optical Properties of Aerosols and Clouds: The Software Package OPAC*.
- Hillaire 2020, slides of his talk on Unreal Engine (Epic Games), course *Physically Based Shading in Theory and Practice*, SIGGRAPH 2020.
- Karis 2013, *Real Shading in Unreal Engine 4*.
- Kelemen and Szirmay-Kalos 2001, *A Microfacet Based Coupled Specular-Matte BRDF Model with Importance Sampling*.
- Kulla and Conty 2017, *Revisiting Physically Based Shading at Imageworks*.
- Lagarde 2011, *Adopting a Physically Based Shading Model*.
- Lagarde and de Rousiers 2014, *Moving Frostbite to Physically Based Rendering*.
- Pope and Fry 1997, *Absorption Spectrum (380 to 700 nm) of Pure Water*.
- Schlick 1994, *An Inexpensive BRDF Model for Physically-Based Rendering*.
- Walter et al. 2007, *Microfacet Models for Refraction through Rough Surfaces*.
- Wronski 2014, *Volumetric Fog: Unified Compute Shader-Based Solution to Atmospheric Scattering*.
- [VIPT](https://github.com/noasden/VIPT) (GPL-3.0), commit `759e553`.
