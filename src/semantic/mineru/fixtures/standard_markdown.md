RESEARCH ARTICLE

# An LED-Based structured illumination microscope using a digital micromirror device and GPU accelerated image reconstruction

**Musa Aydın**[**ID**](https://orcid.org/0000-0002-5825-2230)**1\*, Yiğit Uysallı2**, Ekin Ö zgönülID2**, Berna Morova2,3, Fatmanur Tiryaki4, Elif Nur Firat-Karalar4,5, Buket Doğan6, Alper Kiraz**[**ID**](https://orcid.org/0000-0001-7977-1286)**2,3,7\***

![](images/page_0_image_4.jpg)

1 Department of Computer Engineering, Fatih Sultan Mehmet Vakif University, Istanbul, Turkey, 2 Department of Physics, Koç University, Istanbul, Turkey, 3 KUTTAM, Koç University Research Center for Translational Medicine, Istanbul, Turkey, 4 Department of Molecular Biology and Genetics, Koç University, Istanbul, Turkey, 5 School of Medicine, Koç University, Istanbul, Turkey, 6 Department of Computer Engineering, Marmara University, Istanbul, Turkey, 7 Department of Electrical and Electronics Engineering, Koç University, Istanbul, Turkey

\* maydin@fsm.edu.tr (MA); akiraz@ku.edu.tr (AK)

## OPEN ACCESS

**Citation:** Aydın M, Uysallı Y, Özgönül E, Morova B, Tiryaki F, Firat-Karalar EN, et al. (2022) An LED-Based structured illumination microscope using a digital micromirror device and GPU accelerated image reconstruction. PLoS ONE 17(9): e0273990. [https://doi.org/10.1371/journal.pone.0273990](https://doi.org/10.1371/journal.pone.0273990)

**Editor:** David Mayerich, University of Houston, UNITED STATES

**Received:** January 16, 2022

**Accepted:** August 16, 2022

**Published:** September 9, 2022

**Copyright:** © 2022 Aydın et al. This is an open access article distributed under the terms of the [Creative Commons Attribution License](http://creativecommons.org/licenses/by/4.0/), which permits unrestricted use, distribution, and reproduction in any medium, provided the original author and source are credited.

**Data Availability Statement:** All relevant data and codes are within the Supporting information files.

**Funding:** Funded studies This work was supported by Marmara University Scientific Research Projects Coordination Unit (Project Number: FEN-C-DRP-110618-) and TÜBİTAK (Grant No. 118F529). A. Kiraz acknowledges partial support from the Turkish Academy of Sciences (TÜBA). The funders had no role in study design, data collection and analysis, decision to publish, or preparation of the manuscript.

## Abstract

When combined with computational approaches, fluorescence imaging becomes one of the most powerful tools in biomedical research. It is possible to achieve resolution figures beyond the diffraction limit, and improve the performance and flexibility of high-resolution imaging systems with techniques such as structured illumination microscopy (SIM) reconstruction. In this study, the hardware and software implementation of an LED-based superresolution imaging system using SIM employing GPU accelerated parallel image reconstruction is presented. The sample is illuminated with two-dimensional sinusoidal patterns with various orientations and lateral phase shifts generated using a digital micromirror device (DMD). SIM reconstruction is carried out in frequency space using parallel CUDA kernel functions. Furthermore, a general purpose toolbox for the parallel image reconstruction algorithm and an infrastructure that allows all users to perform parallel operations on images without developing any CUDA kernel code is presented. The developed image reconstruction algorithm was run separately on a CPU and a GPU. Two different SIM reconstruction algorithms have been developed for the CPU as mono-thread CPU algorithm and multi-thread OpenMP CPU algorithm. SIM reconstruction of 1024 × 1024 px images was achieved in 1.49 s using GPU computation, indicating an enhancement by \*28 and \*20 in computation time when compared with mono-thread CPU computation and multi-thread OpenMP CPU computation, respectively.

## 1 Introduction

Fluorescence microscopy is a key imaging modality enabling visualization of specific sub-cellular structures that are highlighted with fluorescence markers. In wide-field illumination fluorescence microscopy where the sample is illuminated with a homogeneous intensity

**Competing interests:** The authors have declared that no competing interests exist.

distribution across the field, the lateral resolution is limited by the diffraction limit $\left(\frac{\lambda}{2\mathrm{NA}}\right)$ that can be brought down to \*200 nm at visible wavelengths with the use of high numerical aperture (NA) microscope objectives [1, 2].

In order to achieve resolution improvements beyond the diffraction limit, a number of super-resolution imaging techniques have been developed, i.e. photoactivated localization microscopy (PALM), stochastic optical reconstruction microscopy (STORM), stimulated emission depletion microscopy (STED) and structured illumination microscopy (SIM) [3–7]. In addition to these techniques, the anisotropic resolution of the 2D camera detector can be used to improve the spatial resolution of microscopic images [8]. In this work, SIM is selected as the method of choice due to its relative ease of setup and cost-effective nature. Majority of the SIM setups in the literature employ spatial light modulators (SLMs) [9, 10]. In such an exemplary system, in order to obtain accurate illumination patterns and phase shifts, sequential optical components are used together with an SLM [11]. An SLM positioned in the camera conjugate plane generates the periodic phase patterns. Following the SLM, a liquid crystal waveplate rotates the laser beams to ensure the beam is s-polarized. Finally, a rotating mask is used in order to select the desired diffraction orders. In another work, Markwirth et al. developed a real time image reconstruction system using an SLM. In that work, the setup employed a graphics processing unit (GPU) for real time image reconstruction, a Fourier mask and a polarizer were used to select the desired diffraction orders together with an SLM in a SIM configuration [12]. SIM devices developed using an SLM are relatively expensive and fragile [13–15].

A common and cost-effective alternative for illumination pattern generation is the digital micromirror device (DMD) technology. Laser sources have been frequently used with DMDs for generation of high-contrast illumination patterns in SIM setups [16, 17]. Due to its periodic surface, the DMD creates a blazed grating effect and generates multiple diffractive orders. �1 diffracted orders are then selected and using a polarizer the equivalence of the polarization of diffracted beams are ensured. Such setups utilizing lasers as sources require high precision alignment and are generally costly. In addition, there are low-cost studies that use LED and DMD instead of laser. Dan et al., performed optical sectioning by reconstructing the raw images obtained from the sample illuminated with three DMD illumination patterns with 90 phase difference between them and obtained a 3D high resolution image [18]. In this work, we used a DMD together with LEDs as sources, strongly reducing the complexity of the SIM setup. Hence we took advantage of the low cost, high frame-rate and wide availability of DMD systems [19]. Combined with LED illumination, no additional polarization maintenance was required and diffractive effects were not observed due to the incoherent nature of LED sources. On the other hand, LED illumination is an incoherent illumination mode that reduces speckle noise caused by laser interference [20]. In our setup, square wave modulated intensity patterns were loaded onto the DMD which were later turned into sinusoidally modulated intensity patterns via the diffraction were displayed on the DMD and imaged onto the sample to achieve super-resolution fluorescence microscopy employing conventional striped SIM illumination. Furthermore, the system we have developed has three different colours of programmatically controllable LEDs, enabling multi-spectral imaging of samples with the addition of a suitable filter set.

In this study, we introduce a MATLAB based parallel image reconstruction algorithm utilizing a custom computer code in CUDA programming language that achieves GPU acceleration of SIM reconstruction. Users can run their programs in parallel without having any prior understanding of parallel programming by simply giving arguments to the appropriate

routines. Using GPU acceleration we achieve a speed enhancement of up to \*28 in SIM reconstruction of images with 1028 × 1028 px.

This paper is organized as follows. Section 2 describes the theory of SIM. Section 3 describes the experimental setup. In Section 4, the steps of the image reconstruction algorithm are explained. In Section 5, GPU-based parallel image reconstruction technique is described. In Section 6, the results obtained from this study are shown and discussed. Conclusions are drawn in Section 7.

## 2 Theory of structured illumination microscopy

SIM is a microscopic super-resolution imaging modality employing spatially modulated illumination patterns and post-processing for obtaining images with a resolution exceeding the diffraction limit. In conventional SIM, the illumination pattern at the focal plane of the sample consists of a sinusoidal stripe pattern with a high spatial frequency, a well-defined phase and orientation. As an example, Fig 1 shows illumination patterns created in 3 different orientations with the same phase value (the illumination patterns created for all 9 images can be found in S4 Fig in S1 File).

Spatial modulation of the illumination pattern results in shift in the overall frequency spectrum of the image obtained from the sample. This shift enables the detection of high spatial frequency components which are otherwise undetectable due to the diffraction limit set forth by the microscope objective. In SIM, a single high resolution image is created by running the image reconstruction algorithm with the obtained raw images under all illumination patterns.

In order to create the characteristic formulation of a microscopic system, the optical system characteristics can be determined by an impulse response. When an input impulse function is given, the output of the system is calculated by the convolution of the input and the impulse [21]. The basic mathematical formulation of image formation in an optical imaging system is given as [22]:

![](images/page_2_image_8.jpg)

Fig 1. Exemplary illumination patterns created in 3 different orientations $\theta_{1}=0^{\circ},\theta_{2}=120^{\circ},\theta_{3}=60^{\circ}$ with the same phase value of $\varphi = 120^{\circ}$ [https://doi.org/10.1371/journal.pone.0273990.g001](https://doi.org/10.1371/journal.pone.0273990.g001)

$$
D (\boldsymbol {r}) = [ E _ {m} (\boldsymbol {r}) \otimes P S F (\boldsymbol {r}) ],\tag{1}
$$

where, D(r) is the optical intensity information detected by the detector (e.g. CMOS camera), $E_{m}(r)$ is the distribution of the sample fluorescence emission, PSF(r) is the point spread function of the microscope, $r\equiv (x,y)$ is two dimensional spatial position vector at the image plane and ⊗ denotes the convolution operation. Fourier transform of Eq 1 reveals:

$$
\tilde {D} (\boldsymbol {k}) = \left[ \tilde {E} _ {m} (\boldsymbol {k}) \cdot O T F (\boldsymbol {k}) \right],\tag{2}
$$

where, the optical transfer function OTF(k) is the Fourier transform of PSF(r) and k is the spatial frequency vector. OTF(k) indicates the the spatial frequencies accessible by the microscope. In a conventional fluorescence microscope, the fluorescence intensity detected at the image plane is directly proportional to the illumination light intensity, I(r), and is calculated as:

$$
E _ {m} (\boldsymbol {r}) = I (\boldsymbol {r}) \cdot S (\boldsymbol {r}),\tag{3}
$$

where $S(\pmb{r})$ indicates the fluorescence emission distribution of the sample. Fourier transform of Eq 3 reveals:

$$
\tilde {E} _ {m} (\boldsymbol {k}) = \tilde {I} (\boldsymbol {k}) \otimes \tilde {S} (\boldsymbol {k}).\tag{4}
$$

Substitution of Eq 4 in Eq 2 reveals:

$$
\tilde {D} (\boldsymbol {k}) = [ \tilde {I} (\boldsymbol {k}) \otimes \tilde {S} (\boldsymbol {k}) ] \cdot O T F (\boldsymbol {k}).\tag{5}
$$

Hence, for uniform illumination, namely the wide-field illumination, I(r) will take a constant value, and the resulting image will be the product of the sample and the OTF(k), revealing:

$$
\tilde {D} (\boldsymbol {k}) = \tilde {S} (\boldsymbol {k}) \cdot O T F (\boldsymbol {k}).\tag{6}
$$

According to Eq 6, all spatial frequency components of the image detected by the microscope will be limited by the spatial frequency bandwidth of the OTF(k). In SIM however, the sample is illuminated with patterns modulated in the form of sinusoidally distributed stripes. A sinusoidally modulated illumination distribution can be expressed as:

$$
I (\boldsymbol {r}) = I _ {0} \left[ 1 + m \cos \left(2 \pi \boldsymbol {k} _ {\boldsymbol {\theta}} \cdot \boldsymbol {r} + \boldsymbol {+} \right. \right],\tag{7}
$$

where $k_{\theta}$ and φ are the magnitude of the frequency vector and initial phase angle value of the sinusoidal illumination pattern, respectively. $I_{0}$ and m are constants that specify the average light intensity and the modulation depth. Fourier transform of Eq 7 then reveals:

$$
\tilde {I} (\boldsymbol {k}) = I _ {0} \Big [ \delta (\boldsymbol {k}) + \frac {m}{2} \cdot e ^ {i \varphi} \delta (\boldsymbol {k} - \boldsymbol {k} _ {\boldsymbol {\theta}}) + \frac {m}{2} \cdot e ^ {- i \varphi} \delta (\boldsymbol {k} + \boldsymbol {k} _ {\boldsymbol {\theta}}) \Big ].\tag{8}
$$

Substituting Eq 8 into Eq 5, the frequency spectrum of the obtained image, which is modulated with sinusoidal illumination pattern, is obtained as:

$$
\tilde {D} (\boldsymbol {k}) = I _ {0} \Big [ \tilde {S} (\boldsymbol {k}) + \frac {m}{2} e ^ {i \varphi} \tilde {S} (\boldsymbol {k} - \boldsymbol {k} _ {\boldsymbol {\theta}}) + \frac {m}{2} e ^ {- i \varphi} \tilde {S} (\boldsymbol {k} + \boldsymbol {k} _ {\boldsymbol {\theta}}) \Big ] \cdot O T F (\boldsymbol {k}).\tag{9}
$$

Here, the first term, $I_0\tilde{S} (\pmb {k})$ , corresponds to the frequency spectrum obtained by conventional wide-field illumination microscopy. OTF imposes a cutoff spatial frequency $k_{c}=2\pi\frac{2NA}{\lambda}$ (NA numerical aperture, λ wavelength) such that $k\leq k_{c}$ is satisfied in the frequency spectrum of the obtained image due to the Abbe diffraction limit [23]. The actual experimental cutoff frequency is generally lower due to additional optical elements and vibrations coupling into the system. Hence, the microscope objective works as a low pass filter in frequency domain, and images can be obtained between $\pm k_{c}$ cutoff bands.

The $2^{nd}$ and $3^{rd}$ terms in Eq $9(I_{0}\frac{m}{2}e^{i\phi}\tilde{S}(\boldsymbol{k}-\boldsymbol{k}_{\theta}),I_{0}\frac{m}{2}e^{-i\phi}\tilde{S}(\boldsymbol{k}+\boldsymbol{k}_{\theta})$ respectively) indicate the additional frequency content of the detector image that fall within the cutoff frequency range of $k\leq k_{c}$ thanks to the sinusoidal modulation of the illumination pattern. This additional information resides outside the OTF cutoff frequency and thus can be employed to obtain image resolution beyond the diffraction limit by combining images obtained using sinusoidal illumination patterns with different phases, $k_{\theta}$ represents the spatial frequency vector of the sinusoidal illumination pattern where θ indicates the orientation of the sinusoidal illumination pattern.

In conventional stripe SIM, a total of 9 raw images are obtained. These images are modulated by illumination patterns with three different θ values $(0,\frac{\pi}{3},\frac{2\pi}{3})$ each generated with three different φ values $\left(0,\frac{2\pi}{3},\frac{4\pi}{3}\right)$ at each orientation. As a result of modulation, the center point of the image $\tilde{S} (\pmb {k} - \pmb{k}_{\theta})$ is shifted by $k_{\theta}$ These raw images are then shifted back to their original positions in frequency space as specified in Eq 9. This reveals the following linear set of equations which can be solved for $\tilde{D} (\pmb {k})$

$$
\left[ \begin{array}{c} \tilde {D} _ {\varphi_ {1}} (\boldsymbol {k}) \\ \tilde {D} _ {\varphi_ {2}} (\boldsymbol {k}) \\ \tilde {D} _ {\varphi_ {3}} (\boldsymbol {k}) \end{array} \right] = I _ {0} M \cdot \left[ \begin{array}{c} \tilde {S} (\boldsymbol {k}) \cdot O T F (k) \\ \tilde {S} (\boldsymbol {k} - \boldsymbol {k} _ {\boldsymbol {\theta}}) \cdot O T F (k) \\ \tilde {S} (\boldsymbol {k} + \boldsymbol {k} _ {\boldsymbol {\theta}}) \cdot O T F (k) \end{array} \right],\tag{10a}
$$

$$
M = \left[ \begin{array}{c c c} 1 & \frac {m}{2} e ^ {i \varphi_ {1}} & \frac {m}{2} e ^ {- i \varphi_ {1}} \\ 1 & \frac {m}{2} e ^ {i \varphi_ {2}} & \frac {m}{2} e ^ {- i \varphi_ {2}} \\ 1 & \frac {m}{2} e ^ {i \varphi_ {3}} & \frac {m}{2} e ^ {- i \varphi_ {3}} \end{array} \right].\tag{10b}
$$

Here, the OTF emerges as the most critical parameter needed for solving the set of equations, which is experimentally determined for a given SIM setup. The raw images $\tilde{D}_{\varphi_1}(\boldsymbol{k})$ $\tilde{D}_{\varphi_2}(\boldsymbol {k}),\tilde{D}_{\varphi_3}(\boldsymbol {k})$ obtained for three different phase values $\left(\varphi_{1} = 0^{\circ},\varphi_{2} = 120^{\circ},\varphi_{3} = 240^{\circ}\right)$ are given in Eq 10. Images encoded by illumination patterns with different phase values are obtained when the separated frequency components for the raw images are calculated. $\tilde{S}(\boldsymbol{k})$ $\tilde{S} (\pmb {k} - \pmb{k}_{\theta}),\tilde{S} (\pmb {k} + \pmb{k}_{\theta})$ functions are obtained separately when the equation system below is solved:

$$
\left[ \begin{array}{c} \tilde {S} (\boldsymbol {k}) \cdot O T F (\boldsymbol {k}) \\ \tilde {S} (\boldsymbol {k} - \boldsymbol {k} _ {\boldsymbol {\theta}}) \cdot O T F (\boldsymbol {k}) \\ \tilde {S} (\boldsymbol {k} + \boldsymbol {k} _ {\boldsymbol {\theta}}) \cdot O T F (\boldsymbol {k}) \end{array} \right] = M ^ {- 1} \left[ \begin{array}{c} \tilde {D} _ {\varphi_ {1}} (\boldsymbol {k}) \\ \tilde {D} _ {\varphi_ {2}} (\boldsymbol {k}) \\ \tilde {D} _ {\varphi_ {3}} (\boldsymbol {k}) \end{array} \right].\tag{11}
$$

When the modulated raw images are multiplied by the inverse of the M matrix, the spectral components are correctly separated according to Eq 11 revealing the solutions for $\tilde{S} (\pmb {k})$ $\tilde{S} (\pmb {k} - \pmb{k}_{\theta}),\tilde{S} (\pmb {k} + \pmb{k}_{\theta})$ . The resulting nine functions are shifted in the spatial frequency domain, combined, and super resolution images are obtained by inverse Fourier transform. These steps are described in detail in Section 4.

![](images/page_5_image_3.jpg)

Fig 2. Schematic of the home-built LED-based SIM setup.

[https://doi.org/10.1371/journal.pone.0273990.g002](https://doi.org/10.1371/journal.pone.0273990.g002)

## 3 Experimental setup

A home-built, LED-based, compact, low-cost SIM setup employing a DMD was used in the experiments (Fig 2) (see S16 Fig in S1 File for a picture of the setup).

In the experimental setup, an oil immersion 60x/1.4 N.A. objective and a f = 200 mm tube lens (L2) form an infinity corrected microscope with 60x magnification. The illumination patterns generated by the DLP projection module (Texas Instruments DLP LightCrafter DLP3000 Evaluation Module) are coupled into the microscope via a f = 30 mm lens (L1) and imaged onto the sample in the focal plane of the objective lens.

A dichroic mirror (DC1) and a flip mirror (M1) located in the illumination path are used to reflect the excitation beam onto the sample. The returning signal from the sample is magnified 1.6 times with lenses L2 (f = 30 mm and L3 $(f = 50\mathrm{mm})$ , and filtered using an appropriate emission filter selected from the wheel. The fluorescence image is registered via a 2MP monochrome sCMOS camera (CS2100M-USB, Thorlabs) placed after the emission filter. The computer used for all experimental studies has the following specifications (Intel Core i7–8700k, 16GB DDR4 2666 MHz RAM, Nvidia Geforce GTX 1070 8GB DDR5 2048 CUDA Cores, Memory Bus 256 Bit). A series of image pre-processing steps, i.e. histogram matching and median filtering, are performed before SIM image reconstruction algorithm, for detailed information about the pre-processing steps please see Section 4 in S1 File.

For SIM pattern generation using DLP LightCrafter DLP3000 Evaluation Module, a function called patternGenerator (see S5 and S6 Figs in S1 File) has been developed. This function takes phase and period values as parameters and creates illumination patterns in binary image format using these values. The generated patterns are in fact square wave functions since the DMD pixels have only two illumination states. The pattern, when projected onto the sample, will be smoothed out due to the PSF and turn into a sinusoidal pattern. Eq 7 is used to create the illumination patterns and there is a $\varphi_{n} = 120^{\circ}$ phase difference between each illumination pattern. Each of the mirrors on the DMD correspond to a pixel in an illumination pattern image. To create a phase difference of $\varphi_{n} = 120^{\circ}$ between the three illumination patterns in each angular orientation, illumination patterns are created on the DMD chip as a binary image with a minimum period of six pixels (three pixels on, three pixels off). DMD pixels must be at least 6 px/period to create a $\varphi_{n}=120^{\circ}$ phase difference between each illumination pattern. Fig 3 illustrates how illumination patterns are created by programming DMD mirrors.

As shown in Fig 3(b), all pixels are shifted horizontally by 2 positions to create a $\varphi_{n}=120^{\circ}$ phase difference between the three illumination patterns. Fig 3(c) shows three illumination patterns with the same angular orientation and a phase difference of $\varphi_{n}=120^{\circ}$ between them.

## 4 Estimation of the experimental parameters and SIM reconstruction

Phase shift estimation and illumination frequency estimation processes, which are two important steps of the developed image reconstruction algorithm, are explained in this Section. Phase shift estimation is achieved with step following peak finding in the spatial frequency domain. The modulation frequency estimation of illumination patterns is calculated with phase only correlation [24]. In this Section we describe the steps followed for both estimation processes in detail. Accurate determination of these experimental parameters is one of the most crucial steps in SIM reconstruction. These parameters should be accurately determined for each of the 9 illumination patterns prior to SIM reconstruction as ill-determined parameters often lead artefacts in the reconstructed final images [25, 26] (see S1 Fig in S1 File).

## 4.1 Estimation of experimental phase shift

During SIM image acquisition, the sample is sequentially illuminated with periodic illumination patterns with different phase values and orientation angles as specified in Eq 7. For image reconstruction, each spectral component corresponding to unique $k_{\theta}$ values must then be separated. After each spectral component in Eq 11 is solved using the phase information of the illumination patterns that modulate the raw images, the center points of the images $\tilde{S}(\boldsymbol{k})$

$\tilde{S} (\pmb {k} - \pmb{k}_{\theta})$ and $\tilde{S} (\pmb {k} + \pmb{k}_{\theta})$ are calculated for $0, -\boldsymbol{k}_{\theta}, +\boldsymbol{k}_{\theta}$ orientations. The phase shift of illumination patterns in a specific region of raw images obtained in a $\theta = 0^{\circ}$ orientation and modulated with three separate phase values is schematically shown in Fig 3. The region marked with a yellow line on the images in Fig 3 shows the beginning of the period of the illumination pattern that modulates the image. As seen in the resulting images, a phase difference of $\varphi = 120^{\circ}$ exists between the illumination patterns on the image. At the bottom of Fig 3(d)–3(f) the positions and states of the DMD mirrors which are used for the generation of the corresponding illumination patterns are indicated.

The phase values cannot be assumed to be equal to those defined for the DMD illumination patterns, and should be experimentally extracted from detector images. Each DMD illumination pattern is originally constructed with a phase shift of $\varphi = 0^{\circ},120^{\circ}$ and $240^{\circ}$ . The actual phase however, depends on the optical pathway and the DMD position relative to the sample and should be determined experimentally. In SIM literature, different methods are reported for phase shift estimation from detector images. K, Wicker et al. proposed an iterative method for phase shift estimation with cross-correlation [27]. The method comes together with a relatively high computational cost due to its iterative nature. In addition to iterative phase shift estimation, K. Wicker et al. proposed a method that makes phase shift estimation with non-recursive auto-correlation [28], and the method may produce erroneous results when the spatial frequency of the illumination pattern is low. If the resulting raw images have low SNR or high background blur and the presence of noise from imaging devices (e.g. camera readout noise), the performance of image reconstruction will degrade considerably and will cause residual artefact to occur in the final image [28]. In this study, the phase shift calculation was performed by estimating peak positions in the spatial frequency domain. The developed method is known as “phase of peak” in the literature, and has been used in different studies

φ=0